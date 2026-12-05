#pragma once

#include "proxydx/d3d9header.h"

struct ScreenshotFormat {
    const char* extension;
    D3DXIMAGE_FILEFORMAT fileFormat;
};

// Indexed by Configuration.SSFormat, in the order of mge-config's ScreenshotFormat.
constexpr ScreenshotFormat screenshotFormats[] = {
    { ".bmp", D3DXIFF_BMP },
    { ".jpg", D3DXIFF_JPG },
    { ".dds", D3DXIFF_DDS },
    { ".png", D3DXIFF_PNG },
    { ".tga", D3DXIFF_TGA },
};

// Writes a captured surface to path. Returns E_FAIL if the PNG encoder fails, and the D3D or
// D3DX error for any other failure.
HRESULT saveScreenshotSurface(IDirect3DSurface9* surface, const char* path, D3DXIMAGE_FILEFORMAT fileFormat);
