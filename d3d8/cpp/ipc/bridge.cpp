#include "ipc/bridge.h"
#include "support/log.h"

#include <cmath>

IPC::MapViewOfFile3_t IPC::MapViewOfFile3 = nullptr;
IPC::UnmapViewOfFileEx_t IPC::UnmapViewOfFileEx = nullptr;
IPC::VirtualAlloc2_t IPC::VirtualAlloc2 = nullptr;

bool IPC::initImports() {
    auto kernel32 = LoadLibraryA("Kernel32.dll");
    if (kernel32 == NULL) {
        return false;
    }

    auto kernelbase = LoadLibraryA("Kernelbase.dll");
    if (kernelbase == NULL) {
        FreeLibrary(kernel32);
        return false;
    }

    // the docs claim MapViewOfFile3 and VirtualAlloc2 are in kernel32, but they're actually in kernelbase
    IPC::MapViewOfFile3 = reinterpret_cast<IPC::MapViewOfFile3_t>(GetProcAddress(kernelbase, "MapViewOfFile3"));
    IPC::UnmapViewOfFileEx = reinterpret_cast<IPC::UnmapViewOfFileEx_t>(GetProcAddress(kernel32, "UnmapViewOfFileEx"));
    IPC::VirtualAlloc2 = reinterpret_cast<IPC::VirtualAlloc2_t>(GetProcAddress(kernelbase, "VirtualAlloc2"));

    auto success = IPC::MapViewOfFile3 != nullptr && IPC::UnmapViewOfFileEx != nullptr && IPC::VirtualAlloc2 != nullptr;
    if (!success) {
        FreeLibrary(kernel32);
        FreeLibrary(kernelbase);
        IPC::MapViewOfFile3 = nullptr;
        IPC::UnmapViewOfFileEx = nullptr;
        IPC::VirtualAlloc2 = nullptr;
    }

    return success;
}

ViewFrustum::ViewFrustum(const D3DXMATRIX* projection, const D3DXMATRIX* view) {
    frustum[0].a = projection->_13;
    frustum[0].b = projection->_23;
    frustum[0].c = projection->_33;
    frustum[0].d = projection->_43;

    frustum[1].a = projection->_14 - projection->_13;
    frustum[1].b = projection->_24 - projection->_23;
    frustum[1].c = projection->_34 - projection->_33;
    frustum[1].d = projection->_44 - projection->_43;

    frustum[2].a = projection->_14 + projection->_11;
    frustum[2].b = projection->_24 + projection->_21;
    frustum[2].c = projection->_34 + projection->_31;
    frustum[2].d = projection->_44 + projection->_41;

    frustum[3].a = projection->_14 - projection->_11;
    frustum[3].b = projection->_24 - projection->_21;
    frustum[3].c = projection->_34 - projection->_31;
    frustum[3].d = projection->_44 - projection->_41;

    frustum[4].a = projection->_14 - projection->_12;
    frustum[4].b = projection->_24 - projection->_22;
    frustum[4].c = projection->_34 - projection->_32;
    frustum[4].d = projection->_44 - projection->_42;

    frustum[5].a = projection->_14 + projection->_12;
    frustum[5].b = projection->_24 + projection->_22;
    frustum[5].c = projection->_34 + projection->_32;
    frustum[5].d = projection->_44 + projection->_42;

    // Extract the planes before introducing the view translation. Subtracting the
    // far-plane columns after view * projection loses precision far from the origin.
    if (view) {
        // The plane coefficients transform by the transpose of world-to-view.
        D3DXMATRIX transposedView;
        D3DXMatrixTranspose(&transposedView, view);
        for (auto& plane : frustum) {
            const D3DXVECTOR4 viewPlane(plane.a, plane.b, plane.c, plane.d);
            D3DXVECTOR4 worldPlane;
            D3DXVec4Transform(&worldPlane, &viewPlane, &transposedView);
            plane = D3DXPLANE(worldPlane.x, worldPlane.y, worldPlane.z, worldPlane.w);
        }
    }

    for (auto& plane : frustum) {
        const D3DXPLANE unnormalized = plane;
        D3DXPlaneNormalize(&plane, &unnormalized);
    }
}

ViewFrustum::Containment ViewFrustum::ContainsSphere(const BoundingSphere& sphere) const {
    float dist[6];
    size_t f;

    for (f = 0; f < 6; ++f) {
        dist[f] = D3DXPlaneDotCoord(&frustum[f], &sphere.center);
        if (dist[f] + sphere.radius < 0) {
            return OUTSIDE;
        }
    }

    for (f = 0; f < 6; ++f) {
        if (std::fabs(dist[f]) < sphere.radius) {
            return INTERSECTS;
        }
    }

    return INSIDE;
}

ViewFrustum::Containment ViewFrustum::ContainsBox(const BoundingBox& box) const {
    for (size_t f = 0; f < 6; ++f) {
        D3DXVECTOR4 extent;

        extent.x = std::fabs(D3DXPlaneDotNormal(&frustum[f], &box.vx));
        extent.y = std::fabs(D3DXPlaneDotNormal(&frustum[f], &box.vy));
        extent.z = std::fabs(D3DXPlaneDotNormal(&frustum[f], &box.vz));
        extent.w = D3DXPlaneDotCoord(&frustum[f], &box.center);

        if (extent.w + extent.x + extent.y + extent.z < 0) {
            return OUTSIDE;
        }
    }

    // Skipping multi-plane corner cases remains conservative for culling.

    return INSIDE;
}
