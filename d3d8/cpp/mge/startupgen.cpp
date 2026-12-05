#include "startupgen.h"

#include "configuration.h"
#include "distantland.h"
#include "support/log.h"
#include "support/winheader.h"

#include <cstdio>
#include <cstring>

namespace {
    // FakeDirect3DCreate runs on every Direct3DCreate8 call, and launchServer stops a running
    // host before it starts another, so only the first call may launch.
    bool launchAttempted = false;

    bool fileExists(const char* path) {
        DWORD attrs = GetFileAttributesA(path);
        return attrs != INVALID_FILE_ATTRIBUTES && !(attrs & FILE_ATTRIBUTE_DIRECTORY);
    }

    bool directoryFromProcess(char* root, size_t rootSize) {
        DWORD length = GetModuleFileNameA(NULL, root, static_cast<DWORD>(rootSize));
        if (length == 0 || length >= rootSize) {
            return false;
        }

        for (char* p = root + std::strlen(root); p != root; --p) {
            if (*p == '\\' || *p == '/') {
                *p = 0;
                return true;
            }
        }
        return false;
    }

    bool pathJoin(char* output, size_t outputSize, const char* left, const char* right) {
        int written = std::snprintf(output, outputSize, "%s\\%s", left, right);
        return written > 0 && static_cast<size_t>(written) < outputSize;
    }

}

namespace StartupGeneration {
    void launchEarlyHost(bool isMW) {
        if (launchAttempted) {
            return;
        }
        launchAttempted = true;

        if (!isMW) {
            return;
        }
        if (Configuration.MGEFlags & MGE_DISABLED) {
            LOG::logline("Startup generation skipped: MGE is disabled");
            return;
        }
        if (Configuration.OnlyProxyD3D8To9) {
            LOG::logline("Startup generation skipped: D3D8-to-D3D9 proxy-only mode is enabled");
            return;
        }
        if (!(Configuration.MGEFlags & USE_DISTANT_LAND)) {
            LOG::logline("Startup generation skipped: distant land is disabled");
            return;
        }

        char root[MAX_PATH];
        if (!directoryFromProcess(root, sizeof(root))) {
            LOG::logline("Startup generation skipped: failed to resolve Morrowind root");
            return;
        }

        char exePath[MAX_PATH];
        if (!pathJoin(exePath, sizeof(exePath), root, "mgeHost64.exe") || !fileExists(exePath)) {
            LOG::logline("Startup generation skipped: mgeHost64.exe is missing");
            return;
        }

        if (!DistantLand::ipcClient.launchServer(exePath, root)) {
            return;
        }

        LOG::logline("Startup generation launched persistent 64-bit IPC host");
    }
}
