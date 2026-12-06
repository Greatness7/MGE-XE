#pragma once

#include "ipc/view.h"

#include <cstdint>
#include <unordered_map>
#include <vector>

// Per-subset UV-bound palettes owned by the statics loader, keyed on the subset's vertex buffer.
using StaticUvBoundPaletteMap = std::unordered_map<IDirect3DVertexBuffer9*, std::vector<D3DXVECTOR4>>;

namespace DistantLoaders {
    const StaticUvBoundPaletteMap& staticUvBoundPaletteMap();

    // A palette miss for a non-null static VB is a defect, not a silently accepted identity
    // palette: the streaming path must insert and erase each entry with its buffer.
    void noteMissingPalette();
}



// VisibleSet - Draw loop over a set of visible meshes streamed from the 64-bit host.
// Holds the batching state (buffer/texture/UV animation) that lets a run of meshes
// share device state, and a forward cursor over the host's windowed RenderMesh vector.
// The client never writes these vectors; the 64-bit host appends the visible set and
// the client walks it.
class VisibleSet {
public:
    void Render(IDirect3DDevice9* device,
                unsigned int vertex_size,
                bool parallelRead = false);

    // Distant statics only: their vertex shaders resolve an atlas rect from the shared palette
    // array that `uv_bound_palette_handle` names, indexed by position.w.
    // A null `has_alpha_handle` selects world rendering, which toggles the alpha-test render
    // state instead of the effect variable.
    void Render(IDirect3DDevice9* device,
                ID3DXEffect* effect,
                ID3DXEffect* effectPool,
                D3DXHANDLE texture_handle,
                D3DXHANDLE has_alpha_handle,
                D3DXHANDLE animate_uv_handle,
                D3DXHANDLE world_matrix_handle,
                D3DXHANDLE uv_bound_palette_handle,
                unsigned int vertex_size,
                bool parallelRead = false);

    void RemoveAll() {
        view.clear();
    }

    void SetVector(const IPC::VecView<RenderMesh>& vector);

    std::uint32_t Size() const {
        return view.size();
    }

    bool Empty() const {
        return view.size() == 0;
    }

    void Truncate(std::uint32_t count) {
        view.truncate(count);
    }

    void Reset();
    const RenderMesh& First();
    const RenderMesh& Next();
    bool AtEnd();

private:
    IPC::VecView<RenderMesh> view;
    // Index of the element Next() will return. The view's own cursor cannot serve this role:
    // Next() returns the element it is already sitting on before advancing, so once iteration
    // has begun the view's cursor names the element already handed out, one behind this.
    std::uint32_t next_index = 0;
};
