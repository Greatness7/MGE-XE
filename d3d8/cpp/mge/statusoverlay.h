#pragma once

struct IDirect3DDevice9;

namespace StatusOverlay {
    enum Priority {
        PriorityNormal = 1,
        PriorityWarning = 5,
        PriorityError = 10
    };

    void init(IDirect3DDevice9* device);
    void release();
    void show();
    void setStatus(const char* s, int priority = PriorityNormal);
    void setFPS(float fps);
    void showLastStatus();
};
