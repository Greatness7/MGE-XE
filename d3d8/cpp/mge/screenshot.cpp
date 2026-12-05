#include "screenshot.h"

#include "support/pngsave.h"

HRESULT saveScreenshotSurface(IDirect3DSurface9* surface, const char* path, D3DXIMAGE_FILEFORMAT fileFormat) {
    if (fileFormat != D3DXIFF_PNG) {
        return D3DXSaveSurfaceToFile(path, fileFormat, surface, NULL, NULL);
    }

    // D3DX PNG support does full compression which takes >1 sec to save an image
    // Use a non-compressing PNG encoder for reasonable screenshot times
    D3DSURFACE_DESC desc;
    D3DLOCKED_RECT rect;
    surface->GetDesc(&desc);

    HRESULT hr = surface->LockRect(&rect, NULL, D3DLOCK_READONLY);
    if (FAILED(hr)) {
        return hr;
    }

    const bool saved = pngSaveBGRA(path, rect.pBits, desc.Width, desc.Height, rect.Pitch);
    surface->UnlockRect();
    return saved ? S_OK : E_FAIL;
}
