#pragma once

struct IDirect3DDevice9;
struct IDirect3DTexture9;


namespace BSA {
    void init();
    // A successful load returns one reference to the caller.
    IDirect3DTexture9* loadTexture(IDirect3DDevice9* dev, const char* filename);
    void clearTextureCache();
}
