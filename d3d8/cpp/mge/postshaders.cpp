
#include "proxydx/d3d8header.h"
#include "support/log.h"
#include "configuration.h"
#include "mwpatches.h"
#include "postshaders.h"

#include <algorithm>
#include <cstdio>
#include <cstring>
#include <fstream>
#include <thread>
#include <atomic>




// Must match enum EffectVariableID in postshaders.h
const char* effectVariableList[] = {
    "lastshader", "lastpass", "depthframe", "watertexture",
    "eyevec", "eyepos", "sunvec", "suncol", "sunamb", "sunpos", "sunvis", "HDR",
    "mview", "mproj", "fogcol", "fognearcol", "fogstart", "fogrange", "fognearstart", "fognearrange",
    "rcpres", "fov", "time", "waterlevel", "isInterior", "isUnderwater",
    "pointlightcount", "pointlightpos", "pointlightcol"
};

const int effectVariableCount = sizeof(effectVariableList) / sizeof(const char*);
static_assert(
    effectVariableCount <= sizeof(((MGEShader*)nullptr)->ehVars) / sizeof(D3DXHANDLE),
    "Post-shader variable handles exhausted");
const char* compatibleShader = "MGE XE 0";

const DWORD fvfPost = D3DFVF_XYZRHW | D3DFVF_TEX2;  // XYZRHW -> skips vertex shader
const DWORD fvfBlend = D3DFVF_XYZW | D3DFVF_TEX2;

IDirect3DDevice9* PostShaders::device;
std::vector<std::unique_ptr<MGEShader>> PostShaders::shaders;
std::vector<D3DXMACRO> PostShaders::features;
IDirect3DTexture9* PostShaders::texLastShader;
IDirect3DSurface9* PostShaders::surfaceLastShader;
SurfaceDoubleBuffer PostShaders::doublebuffer;
IDirect3DVertexBuffer9* PostShaders::vbPost;
IDirect3DSurface9* PostShaders::surfReadqueue, *PostShaders::surfReadback;
D3DXVECTOR4 PostShaders::adaptPoint;
float PostShaders::rcpRes[2];



bool PostShaders::init(IDirect3DDevice9* realDevice) {
    device = realDevice;

    if (!initBuffers()) {
        return false;
    }

    if (shaders.empty()) {
        // Read shader config on first load
        startChainCompile();
    }
    else {
        // Reload existing shader list after renderer restart
        // Update applies to all shaders, due to timestamp == 0 set during release()
        updateShaderChain();
    }

    return true;
}

static const D3DXMACRO macroExpFog = { "USE_EXPFOG", "" };
static const D3DXMACRO macroTerminator = { 0, 0 };

// The initial chain load. Its worker only produces bytecode, which it appends to compiledChain
// and owns until the render thread joins it. The render thread makes every effect, texture,
// flag and patch.
struct CompiledShader {
    std::string name;
    DWORD timestamp;
    ID3DXBuffer* bytecode;
};

// The render thread joins this thread in finishChainLoad() or release(). Morrowind calls
// ExitProcess() when the user declines to continue past an error, which skips release() but still
// runs this DLL's static destructors. A joinable std::thread would call std::terminate there, so
// the holder detaches it instead.
struct ChainCompileThread {
    std::thread thread;

    ~ChainCompileThread() {
        if (thread.joinable()) {
            thread.detach();
        }
    }
};

static ChainCompileThread chainCompileThread;
static std::vector<CompiledShader> compiledChain;
static std::atomic<bool> chainCompiled{ false };
static std::atomic<bool> cancelChainCompile{ false };

static void shaderPath(char (&path)[MAX_PATH], const char* name) {
    std::snprintf(path, sizeof(path), "Data Files\\shaders\\XEshaders\\%s.fx", name);
}

static void logShaderErrors(const char* path, ID3DXBuffer* errors) {
    LOG::logline("!! Post shader %s failed to load/compile", path);
    if (errors) {
        LOG::write("!! Shader compile errors:\n");
        LOG::write(reinterpret_cast<const char*>(errors->GetBufferPointer()));
        LOG::write("\n");
    }
    LOG::flush();
}

// Effects precompiled with fxc /T fx_2_0 start with this tag. Mods ship them under the .fx name
// when compiling the source at startup is too slow, and D3DX accepts them in place of source.
static const DWORD precompiledEffectTag = 0xFEFF0901;

static ID3DXBuffer* compileEffectSource(const char* path, const D3DXMACRO* defines) {
    ID3DXEffectCompiler* compiler = nullptr;
    ID3DXBuffer* bytecode = nullptr;
    ID3DXBuffer* errors = nullptr;

    HRESULT hr = D3DXCreateEffectCompilerFromFile(path, defines, nullptr, 0, &compiler, &errors);
    if (SUCCEEDED(hr)) {
        if (errors) {
            errors->Release();
            errors = nullptr;
        }
        hr = compiler->CompileEffect(0, &bytecode, &errors);
        compiler->Release();
    }

    if (FAILED(hr)) {
        logShaderErrors(path, errors);
        if (bytecode) {
            bytecode->Release();
            bytecode = nullptr;
        }
    }
    if (errors) {
        errors->Release();
    }
    return bytecode;
}

// Returns the effect's bytecode, which is either the precompiled file itself or its compiled
// source. It needs no device, so the initial chain load runs it off the render thread. Returns
// null after logging any errors. Precompiled effects ignore the defines.
static ID3DXBuffer* loadEffectBytecode(const char* path, const D3DXMACRO* defines) {
    std::ifstream file(path, std::ios::binary | std::ios::ate);
    const std::streamsize size = file.tellg();
    file.seekg(0);

    DWORD tag = 0;
    if (!file.read(reinterpret_cast<char*>(&tag), sizeof(tag)) || tag != precompiledEffectTag) {
        // A compile can take seconds, and this handle would block an editor that saves by
        // replacing the file
        file.close();
        return compileEffectSource(path, defines);
    }

    ID3DXBuffer* bytecode = nullptr;
    if (size <= MAXDWORD && SUCCEEDED(D3DXCreateBuffer(DWORD(size), &bytecode))) {
        file.seekg(0);
        if (file.read(static_cast<char*>(bytecode->GetBufferPointer()), size)) {
            return bytecode;
        }
        bytecode->Release();
    }

    LOG::logline("!! Post shader %s failed to load", path);
    LOG::flush();
    return nullptr;
}

// Creates the device effect for the bytecode and releases the bytecode. A null bytecode, from a
// failed load, gives a null effect.
ID3DXEffect* PostShaders::createEffect(const char* path, ID3DXBuffer* bytecode) {
    if (!bytecode) {
        return nullptr;
    }

    ID3DXEffect* effect = nullptr;
    ID3DXBuffer* errors = nullptr;
    HRESULT hr = D3DXCreateEffect(device, bytecode->GetBufferPointer(), bytecode->GetBufferSize(),
        nullptr, nullptr, D3DXFX_LARGEADDRESSAWARE, nullptr, &effect, &errors);
    bytecode->Release();

    if (FAILED(hr)) {
        logShaderErrors(path, errors);
        effect = nullptr;
    }
    if (errors) {
        errors->Release();
    }
    return effect;
}

// Wraps a new effect as a chain entry, or releases it if it was not written for MGE XE.
std::unique_ptr<MGEShader> PostShaders::createShader(ID3DXEffect* effect, const char* name, DWORD timestamp, const char* path) {
    if (!checkShaderVersion(effect)) {
        effect->Release();
        LOG::logline("## Post shader %s is not version compatible, not loaded", path);
        return nullptr;
    }

    auto shader = std::make_unique<MGEShader>();
    shader->effect = effect;
    shader->name = name;
    shader->timestamp = timestamp;
    shader->enabled = true;

    initShader(&*shader);
    loadShaderDependencies(&*shader);

    LOG::logline("-- Post shader %s loaded", path);
    return shader;
}

void PostShaders::startChainCompile() {
    if (chainCompileThread.thread.joinable()) {
        return; // Already compiling
    }

    // Set shader defines
    features.clear();
    if (Configuration.MGEFlags & EXP_FOG) {
        features.push_back(macroExpFog);
    }
    features.push_back(macroTerminator);

    std::vector<std::string> names;
    for (const char* p = Configuration.ShaderChain; *p; p += strlen(p) + 1) {
        names.emplace_back(p);
    }

    chainCompiled = false;
    cancelChainCompile = false;

    // Compile in the background so the shader compiler does not hold up startup
    chainCompileThread.thread = std::thread([names = std::move(names), defines = features]() {
        char path[MAX_PATH];

        for (const auto& name : names) {
            if (cancelChainCompile) {
                break;
            }

            WIN32_FILE_ATTRIBUTE_DATA fileAttrs;
            shaderPath(path, name.c_str());
            if (!GetFileAttributesEx(path, GetFileExInfoStandard, &fileAttrs)) {
                LOG::logline("!! Post shader %s missing", path);
                continue;
            }

            ID3DXBuffer* bytecode = loadEffectBytecode(path, defines.data());
            if (bytecode) {
                compiledChain.push_back({ name, fileAttrs.ftLastWriteTime.dwLowDateTime, bytecode });
            }
        }

        chainCompiled = true;
    });
}

// Installs the configured chain once its compile has finished. Without wait, it returns false
// while the compile is still running, so per-frame callers can skip post-processing. Callers
// that read or edit the shader list wait instead, so they never see a partial chain.
bool PostShaders::finishChainLoad(bool wait) {
    if (!chainCompileThread.thread.joinable()) {
        return true;
    }
    if (!wait && !chainCompiled) {
        return false;
    }

    chainCompileThread.thread.join();

    char path[MAX_PATH];
    for (auto& compiled : compiledChain) {
        shaderPath(path, compiled.name.c_str());
        if (ID3DXEffect* effect = createEffect(path, compiled.bytecode)) {
            if (auto shader = createShader(effect, compiled.name.c_str(), compiled.timestamp, path)) {
                shaders.push_back(std::move(shader));
            }
        }
    }
    compiledChain.clear();

    orderShaders();

    LOG::logline("-- Shader chain indicates HDR %s", (Configuration.MGEFlags & USE_HDR) ? "On" : "Off");

    if (Configuration.MGEFlags & NO_MW_SUNGLARE) {
        MWPatches::disableSunglare();
        LOG::logline("-- Shader chain replaces standard Morrowind sun glare");
    }

    LOG::logline("-- Post-shader loading completed");
    return true;
}

bool PostShaders::loadNewShader(const char* name) {
    finishChainLoad(true);

    char path[MAX_PATH];
    WIN32_FILE_ATTRIBUTE_DATA fileAttrs;

    shaderPath(path, name);
    if (!GetFileAttributesEx(path, GetFileExInfoStandard, &fileAttrs)) {
        LOG::logline("!! Post shader %s missing", path);
        return false;
    }

    ID3DXEffect* effect = createEffect(path, loadEffectBytecode(path, features.data()));
    if (!effect) {
        return false;
    }

    auto shader = createShader(effect, name, fileAttrs.ftLastWriteTime.dwLowDateTime, path);
    if (!shader) {
        return false;
    }

    // Insert shader at sorted position
    auto p = shader->priority;
    auto it = std::find_if(shaders.begin(), shaders.end(),
                           [=](const auto& s) {
                               return p < s->priority;
                           });
    shaders.insert(it, std::move(shader));
    return true;
}

bool PostShaders::updateShaderChain() {
    finishChainLoad(true);

    char path[MAX_PATH];
    bool updated = false;

    for (auto& s : shaders) {
        WIN32_FILE_ATTRIBUTE_DATA fileAttrs;

        shaderPath(path, s->name.c_str());
        if (!GetFileAttributesEx(path, GetFileExInfoStandard, &fileAttrs)) {
            continue;
        }

        if (s->effect == nullptr || s->timestamp != fileAttrs.ftLastWriteTime.dwLowDateTime) {
            ID3DXEffect* newEffect = createEffect(path, loadEffectBytecode(path, features.data()));

            if (newEffect) {
                if (s->effect) {
                    s->effect->Release();
                }
                s->effect = newEffect;
                s->timestamp = fileAttrs.ftLastWriteTime.dwLowDateTime;

                initShader(&*s);
                loadShaderDependencies(&*s);
                LOG::logline("-- Post shader %s reloaded", path);
                updated = true;
            }
        }
    }

    if (updated) {
        orderShaders();
    }

    return updated;
}

// checkShaderVersion
// Checks effect annotation to see if the shader was designed for MGE XE,
// as MGE shaders use an incompatible set of variables
bool PostShaders::checkShaderVersion(ID3DXEffect* effect) {
    D3DXHANDLE tech, ver;
    const char* verstr;

    tech = effect->GetTechnique(0);
    if (tech == 0) {
        return false;
    }

    ver = effect->GetAnnotationByName(tech, "MGEinterface");
    if (ver == 0) {
        return false;
    }

    if (effect->GetString(ver, &verstr) == D3D_OK) {
        if (std::strcmp(verstr, compatibleShader) == 0) {
            return true;
        }
    }
    return false;
}

// Determine priority from category string
enum struct ShaderPriorityValue : int {
    Scene = 1000000,
    Atmosphere = 2000000,
    Lens = 3000000,
    Sensor = 4000000,
    Tone = 5000000,
    Default = 6000000,
    Final = 9000000,
};

static ShaderPriorityValue getShaderPriority(const std::string& s) {
    if(s == "scene") { return ShaderPriorityValue::Scene; }
    if(s == "atmosphere") { return ShaderPriorityValue::Atmosphere; }
    if(s == "lens") { return ShaderPriorityValue::Lens; }
    if(s == "sensor") { return ShaderPriorityValue::Sensor; }
    if(s == "tone") { return ShaderPriorityValue::Tone; }
    if(s == "final") { return ShaderPriorityValue::Final; }
    return ShaderPriorityValue::Default;
}

void PostShaders::initShader(MGEShader* shader) {
    ID3DXEffect* effect = shader->effect;
    D3DXHANDLE tech, hdr, glare, category, priorityAdjust;

    // Variable handles
    for (int i = 0; i != effectVariableCount; ++i) {
        shader->ehVars[i] = effect->GetParameterByName(0, effectVariableList[i]);
    }

    // Read environment activation flags
    shader->disableFlags = 0;
    D3DXHANDLE ehMGEflags = effect->GetParameterByName(0, "mgeflags");
    if (ehMGEflags) {
        effect->GetInt(ehMGEflags, &shader->disableFlags);
    }

    // Read feature flags
    tech = effect->GetTechnique(0);
    hdr = effect->GetAnnotationByName(tech, "requiresHDR");
    if (hdr) {
        Configuration.MGEFlags |= USE_HDR;
    }
    glare = effect->GetAnnotationByName(tech, "disableSunglare");
    if (glare) {
        Configuration.MGEFlags |= NO_MW_SUNGLARE;
    }

    // Shader priority
    shader->priority = int(ShaderPriorityValue::Default);
    category = effect->GetAnnotationByName(tech, "category");
    if (category) {
        const char *categoryStr = nullptr;
        effect->GetString(category, &categoryStr);
        if (categoryStr) {
            shader->priority = int(getShaderPriority(categoryStr));
        }
    }
    priorityAdjust = effect->GetAnnotationByName(tech, "priorityAdjust");
    if (priorityAdjust) {
        int adjust = 0;
        effect->GetInt(priorityAdjust, &adjust);
        shader->priority += adjust;
    }

    // Constants
    shader->SetFloatArray(EV_rcpres, rcpRes, 2);
}

void PostShaders::loadShaderDependencies(MGEShader* shader) {
    ID3DXEffect* effect = shader->effect;
    char texturepath[MAX_PATH];
    const char* texturesrc;

    for (UINT i = 0; true; ++i) {
        D3DXHANDLE ehTextureRef = effect->GetParameter(0, i);
        if (ehTextureRef == 0) {
            break;
        }

        D3DXHANDLE ehTextureSrc = effect->GetAnnotationByName(ehTextureRef, "src");
        if (ehTextureSrc == 0) {
            continue;
        }

        if (effect->GetString(ehTextureSrc, &texturesrc) == D3D_OK) {
            IDirect3DTexture9* tex;
            std::snprintf(texturepath, sizeof(texturepath), "Data Files\\textures\\%s", texturesrc);

            if (D3DXCreateTextureFromFile(device, texturepath, &tex) == D3D_OK) {
                effect->SetTexture(ehTextureRef, tex);
                tex->Release();
            } else {
                LOG::logline("!! Post shader %s failed to load texture %s", shader->name.c_str(), texturepath);
            }
        }
    }
}

static bool shaderComparator(const std::unique_ptr<MGEShader>& a, const std::unique_ptr<MGEShader>& b) {
    return a->priority < b->priority;
}

void PostShaders::orderShaders() {
    // Shaders without a category have default priority, but should remain in their relative position
    // Approach this by assigning them a new priority based on prev or next available categorized shader
    const int defaultPriority = int(ShaderPriorityValue::Default);

    // Find first categorized shader
    int lastPriority = defaultPriority;
    for(const auto& s : shaders) {
        if (s->priority != defaultPriority) {
            lastPriority = s->priority;
            break;
        }
    }

    // Replace default priorities with last seen priority
    for(auto& s : shaders) {
        if (s->priority == defaultPriority) {
            s->priority = lastPriority;
        }
        else {
            lastPriority = s->priority;
        }
    }

    std::stable_sort(shaders.begin(), shaders.end(), shaderComparator);
}

bool PostShaders::initBuffers() {
    // Check view dimensions
    D3DVIEWPORT9 vp;
    device->GetViewport(&vp);

    // Shaders need to know rcpres
    rcpRes[0] = 1.0f / vp.Width;
    rcpRes[1] = 1.0f / vp.Height;

    // Set up texture buffers
    IDirect3DTexture9* texDoubleBuffer[2];
    UINT w = vp.Width, h = vp.Height;
    HRESULT hr;

    hr = device->CreateTexture(w, h, 1, D3DUSAGE_RENDERTARGET, D3DFMT_A8R8G8B8, D3DPOOL_DEFAULT, &texLastShader, NULL);
    if (hr != D3D_OK) {
        LOG::logline("!! Failed to create post-process render target");
        return false;
    }
    hr = device->CreateTexture(w, h, 1, D3DUSAGE_RENDERTARGET, D3DFMT_A8R8G8B8, D3DPOOL_DEFAULT, &texDoubleBuffer[0], NULL);
    if (hr != D3D_OK) {
        LOG::logline("!! Failed to create post-process render target");
        return false;
    }
    hr = device->CreateTexture(w, h, 1, D3DUSAGE_RENDERTARGET, D3DFMT_A8R8G8B8, D3DPOOL_DEFAULT, &texDoubleBuffer[1], NULL);
    if (hr != D3D_OK) {
        LOG::logline("!! Failed to create post-process render target");
        return false;
    }

    // Buffering setup
    IDirect3DSurface9* surfaceDoubleBuffer[2];

    texLastShader->GetSurfaceLevel(0, &surfaceLastShader);
    texDoubleBuffer[0]->GetSurfaceLevel(0, &surfaceDoubleBuffer[0]);
    texDoubleBuffer[1]->GetSurfaceLevel(0, &surfaceDoubleBuffer[1]);
    doublebuffer.init(texDoubleBuffer, surfaceDoubleBuffer);

    // Skip vertex shader with post-transform vertex buffer
    hr = device->CreateVertexBuffer(4 * 32, 0, 0, D3DPOOL_MANAGED, &vbPost, 0);
    if (hr != D3D_OK) {
        LOG::logline("!! Failed to create post-process verts");
        return false;
    }

    // Format: Post-transform position, texture xy, normalized device xy
    D3DXVECTOR4* v;
    vbPost->Lock(0, 0, (void**)&v, D3DLOCK_DISCARD);
    v[0] = D3DXVECTOR4(-0.5f, h - 0.5f, 0.0f, 1.0f);
    v[1] = D3DXVECTOR4(0, 1, -1, -1);
    v[2] = D3DXVECTOR4(-0.5f, -0.5f, 0.0f, 1.0f);
    v[3] = D3DXVECTOR4(0, 0, -1, 1);
    v[4] = D3DXVECTOR4(w - 0.5f, h - 0.5f, 0.0f, 1.0f);
    v[5] = D3DXVECTOR4(1, 1, 1, -1);
    v[6] = D3DXVECTOR4(w - 0.5f, -0.5f, 0.0f, 1.0f);
    v[7] = D3DXVECTOR4(1, 0, 1, 1);
    vbPost->Unlock();

    // HDR readback system
    hr = device->CreateRenderTarget(1, 1, D3DFMT_A8R8G8B8, D3DMULTISAMPLE_NONE, 0, false, &surfReadqueue, NULL);
    if (hr != D3D_OK) {
        LOG::logline("!! Failed to create HDR surface queue");
        return false;
    }
    hr = device->CreateOffscreenPlainSurface(1, 1, D3DFMT_A8R8G8B8, D3DPOOL_SYSTEMMEM, &surfReadback, NULL);
    if (hr != D3D_OK) {
        LOG::logline("!! Failed to create HDR surface queue");
        return false;
    }
    adaptPoint = D3DXVECTOR4(1.0, 1.0, 1.0, 1.0);

    return true;
}

void PostShaders::release() {
    auto safeRelease = [](auto*& p) { if (p) { p->Release(); p = nullptr; } };

    // Drop an initial chain that was never installed. The next init() compiles it again.
    if (chainCompileThread.thread.joinable()) {
        cancelChainCompile = true;
        chainCompileThread.thread.join();
        for (auto& compiled : compiledChain) {
            compiled.bytecode->Release();
        }
        compiledChain.clear();
    }

    // Release effects, but keep shader vector to preserve API handles, runtime loaded shaders, etc.
    for (auto& s : shaders) {
        safeRelease(s->effect);
        s->timestamp = 0;
    }

    safeRelease(surfaceLastShader);
    safeRelease(texLastShader);

    if (doublebuffer.sourceSurface()) { doublebuffer.sourceSurface()->Release(); }
    if (doublebuffer.sourceTexture()) { doublebuffer.sourceTexture()->Release(); }
    if (doublebuffer.sinkSurface()) { doublebuffer.sinkSurface()->Release(); }
    if (doublebuffer.sinkTexture()) { doublebuffer.sinkTexture()->Release(); }
    doublebuffer.init(nullptr, nullptr, nullptr, nullptr);

    safeRelease(vbPost);
    safeRelease(surfReadqueue);
    safeRelease(surfReadback);
}

int hdrWaitFrames = 0;
static const int HDR_WAIT_FRAME_COUNT = 1;
PostShaders::HDRReadbackState hdrState = PostShaders::HDR_IDLE;

// Store the last read luminance value
float lastLuminance = 0.5f;  // Default middle gray

void PostShaders::evalAdaptHDR(IDirect3DSurface9* source, int environmentFlags, float dt) {
    // Handle the readback state machine
    switch (hdrState) {
    case HDR_IDLE:
        // Start new downsample operation
    {
        RECT rectDownsample = { 0, 0, 512, 512 };
        device->StretchRect(source, 0, doublebuffer.sinkSurface(), &rectDownsample, D3DTEXF_LINEAR);
        doublebuffer.cycle();

        // Continue downsampling to 1x1
        while (rectDownsample.right > 1 || rectDownsample.bottom > 1) {
            RECT rectSrc = rectDownsample;
            rectDownsample.right = std::max(1L, rectSrc.right >> 1);
            rectDownsample.bottom = std::max(1L, rectSrc.bottom >> 1);
            device->StretchRect(doublebuffer.sourceSurface(), &rectSrc, doublebuffer.sinkSurface(), &rectDownsample, D3DTEXF_LINEAR);
            doublebuffer.cycle();
        }

        // Queue the readback
        RECT onePixel = { 0, 0, 1, 1 };
        device->StretchRect(doublebuffer.sourceSurface(), &onePixel, surfReadqueue, 0, D3DTEXF_NONE);
        device->GetRenderTargetData(surfReadqueue, surfReadback);

        // Move to waiting state
        hdrState = HDR_DOWNSAMPLING;
        hdrWaitFrames = 0;
    }
    break;

    case HDR_DOWNSAMPLING:
        // Just count frames while GPU works
        hdrWaitFrames++;
        if (hdrWaitFrames >= HDR_WAIT_FRAME_COUNT) {
            hdrState = HDR_WAITING;
        }
        break;

    case HDR_WAITING:
        // Check if data is ready (one more frame after wait period)
        hdrState = HDR_READY_TO_READ;
        break;

    case HDR_READY_TO_READ:
        // Now safe to read without GPU sync
    {
        D3DLOCKED_RECT lock;
        if (SUCCEEDED(surfReadback->LockRect(&lock, NULL, D3DLOCK_READONLY))) {
            BYTE* data = (BYTE*)lock.pBits;
            float r = data[2] / 255.0f;
            float g = data[1] / 255.0f;
            float b = data[0] / 255.0f;

            // Update the stored luminance
            lastLuminance = 0.27f * r + 0.67f * g + 0.06f * b;

            surfReadback->UnlockRect();
        }

        // Go back to idle to start next cycle
        hdrState = HDR_IDLE;
    }
    break;
    }

    // ALWAYS update adaptation values every frame using the last known luminance
    float environmentScaling = (environmentFlags & 6) ? 2.5f : 1.0f;
    float lambda = exp(-dt / Configuration.HDRReactionSpeed);

    // Use lastLuminance instead of reading r,g,b every frame
    adaptPoint.w = lastLuminance;
    adaptPoint.z = adaptPoint.w * environmentScaling + (adaptPoint.z - adaptPoint.w * environmentScaling) * lambda;
    adaptPoint.y = adaptPoint.w + (adaptPoint.y - adaptPoint.w) * lambda;
    adaptPoint.x = adaptPoint.z / environmentScaling;
}

bool PostShaders::chainWantsPointLights() {
    if (!finishChainLoad(false)) {
        return false;
    }

    for (const auto& shader : shaders) {
        if (shader->enabled && shader->effect && shader->ehVars[EV_pointlightcount]) {
            return true;
        }
    }

    return false;
}

// shaderTime - Applies all post processing shaders for the current frame
void PostShaders::shaderTime(MGEShaderUpdateFunc updateVarsFunc, int environmentFlags, float frameTime) {

    if (!finishChainLoad(false)) {
        return; // Skip rendering this frame if still loading
    }

    IDirect3DSurface9* backbuffer, *depthstencil;

    // Turn off depth stencil use
    device->GetBackBuffer(0, 0, D3DBACKBUFFER_TYPE_MONO, &backbuffer);
    device->GetDepthStencilSurface(&depthstencil);
    device->SetDepthStencilSurface(NULL);

    // Turn off useless states
    device->SetRenderState(D3DRS_ZENABLE, 0);
    device->SetRenderState(D3DRS_ZWRITEENABLE, 0);
    device->SetRenderState(D3DRS_ALPHABLENDENABLE, 0);
    device->SetRenderState(D3DRS_ALPHATESTENABLE, 0);
    device->SetRenderState(D3DRS_FILLMODE, D3DFILL_SOLID);

    // Make sure fogging is off, drivers are not consistent in applying fog to post-transform vertices
    device->SetRenderState(D3DRS_FOGENABLE, 0);

    // Bypass texgen and texture matrix for compatibility with WINE
    // Normally texgen does not run on post-transform vertices, but WINE incorrectly does this
    D3DXMATRIX ident;
    D3DXMatrixIdentity(&ident);
    device->SetTextureStageState(0, D3DTSS_TEXCOORDINDEX, 0);
    device->SetTextureStageState(1, D3DTSS_TEXCOORDINDEX, 1);
    device->SetTransform(D3DTS_TEXTURE0, &ident);
    device->SetTransform(D3DTS_TEXTURE1, &ident);

    // Resolve back buffer to lastshader surface
    device->StretchRect(backbuffer, 0, surfaceLastShader, 0, D3DTEXF_NONE);

    // Set vertex buffer
    device->SetFVF(fvfPost);
    device->SetStreamSource(0, vbPost, 0, 32);
    device->SetRenderState(D3DRS_CULLMODE, D3DCULL_NONE);

    // Evaluate HDR if required
    if (Configuration.MGEFlags & USE_HDR) {
        evalAdaptHDR(surfaceLastShader, environmentFlags, frameTime);
    }

    // Render all those shaders
    for (auto& s : shaders) {
        ID3DXEffect* effect = s->effect;
        UINT passes;

        if (!s->enabled || !effect) {
            continue;
        }
        if (s->disableFlags & environmentFlags) {
            continue;
        }

        updateVarsFunc(&*s);
        s->SetFloatArray(EV_HDR, adaptPoint, 4);
        s->SetTexture(EV_lastshader, texLastShader);
        effect->Begin(&passes, 0);

        for (UINT p = 0; p != passes; ++p) {
            device->SetRenderTarget(0, doublebuffer.sinkSurface());
            s->SetTexture(EV_lastpass, doublebuffer.sourceTexture());

            effect->BeginPass(p);
            device->DrawPrimitive(D3DPT_TRIANGLESTRIP, 0, 2);
            effect->EndPass();

            doublebuffer.cycle();
        }

        effect->End();

        // Avoid another copy by exchanging which surfaces are buffers
        doublebuffer.exchangeSource(&texLastShader, &surfaceLastShader);
    }

    // Copy result to back buffer
    device->StretchRect(surfaceLastShader, 0, backbuffer, 0, D3DTEXF_NONE);

    // Restore render target
    device->SetRenderTarget(0, backbuffer);
    device->SetDepthStencilSurface(depthstencil);
    backbuffer->Release();
    depthstencil->Release();
}

// borrowBuffer - Utility function for distant land to temporarily use a ping-pong buffer
IDirect3DTexture9* PostShaders::borrowBuffer(int n) {
    IDirect3DSurface9* backbuffer;

    // Make a backbuffer copy for temporary use
    doublebuffer.select(n);
    device->GetBackBuffer(0, 0, D3DBACKBUFFER_TYPE_MONO, &backbuffer);
    device->StretchRect(backbuffer, 0, doublebuffer.sourceSurface(), 0, D3DTEXF_NONE);
    backbuffer->Release();

    return doublebuffer.sourceTexture();
}

// applyBlend - Utility function for distant land to render a full-screen shader
void PostShaders::applyBlend() {
    // Render with vertex shader by using a different FVF for the same buffer
    device->SetFVF(fvfBlend);
    device->SetStreamSource(0, vbPost, 0, 32);
    device->SetRenderState(D3DRS_CULLMODE, D3DCULL_NONE);
    device->DrawPrimitive(D3DPT_TRIANGLESTRIP, 0, 2);
}



// Scripting interface for shaders
MGEShader* PostShaders::findShader(const char* shaderName) {
    finishChainLoad(true);

    for (auto& s : shaders) {
        if (s->name == shaderName) {
            return &*s;
        }
    }
    return nullptr;
}

const std::vector<std::unique_ptr<MGEShader>>& PostShaders::listShaders() {
    finishChainLoad(true);
    return shaders;
}

bool PostShaders::setShaderVar(const char* shaderName, const char* varName, bool b) {
    MGEShader* shader = findShader(shaderName);
    if (!shader || !shader->effect) {
        return false;
    }

    D3DXHANDLE ehVar = shader->effect->GetParameterByName(0, varName);
    if (!ehVar) {
        return false;
    }

    shader->effect->SetBool(ehVar, b);
    return true;
}

bool PostShaders::setShaderVar(const char* shaderName, const char* varName, int x) {
    MGEShader* shader = findShader(shaderName);
    if (!shader || !shader->effect) {
        return false;
    }

    D3DXHANDLE ehVar = shader->effect->GetParameterByName(0, varName);
    if (!ehVar) {
        return false;
    }

    shader->effect->SetInt(ehVar, x);
    return true;
}

bool PostShaders::setShaderVar(const char* shaderName, const char* varName, float x) {
    MGEShader* shader = findShader(shaderName);
    if (!shader || !shader->effect) {
        return false;
    }

    D3DXHANDLE ehVar = shader->effect->GetParameterByName(0, varName);
    if (!ehVar) {
        return false;
    }

    shader->effect->SetFloat(ehVar, x);
    return true;
}

bool PostShaders::setShaderVar(const char* shaderName, const char* varName, float* v) {
    MGEShader* shader = findShader(shaderName);
    if (!shader || !shader->effect) {
        return false;
    }

    D3DXHANDLE ehVar = shader->effect->GetParameterByName(0, varName);
    if (!ehVar) {
        return false;
    }

    shader->effect->SetFloatArray(ehVar, v, 4);
    return true;
}

bool PostShaders::setShaderEnable(const char* shaderName, bool enable) {
    MGEShader* shader = findShader(shaderName);
    if (!shader) {
        return false;
    }

    shader->enabled = enable;
    return true;
}



// Effect helpers, silently ignores attempts to set non-existing shader variables
void MGEShader::SetTexture(EffectVariableID id, LPDIRECT3DBASETEXTURE9 tex) {
    if (ehVars[id]) {
        effect->SetTexture(ehVars[id], tex);
    }
}

void MGEShader::SetMatrix(EffectVariableID id, const D3DXMATRIX* m) {
    if (ehVars[id]) {
        effect->SetMatrix(ehVars[id], m);
    }
}

void MGEShader::SetFloatArray(EffectVariableID id, const float* x, int n) {
    if (ehVars[id]) {
        effect->SetFloatArray(ehVars[id], x, n);
    }
}

void MGEShader::SetFloat(EffectVariableID id, float x) {
    if (ehVars[id]) {
        effect->SetFloat(ehVars[id], x);
    }
}

void MGEShader::SetInt(EffectVariableID id, int x) {
    if (ehVars[id]) {
        effect->SetInt(ehVars[id], x);
    }
}

void MGEShader::SetBool(EffectVariableID id, bool b) {
    if (ehVars[id]) {
        effect->SetBool(ehVars[id], b);
    }
}
