#pragma once

#include <thread>
#include <utility>

// A std::thread for static storage. Owners join it on their release paths. Morrowind calls
// ExitProcess() when the user declines to continue past an error, which skips those paths but still
// runs this DLL's static destructors. A joinable std::thread would call std::terminate there, so
// this destructor detaches it instead. Detaching never blocks, so it is safe while
// DLL_PROCESS_DETACH holds the loader lock.
struct DetachingThread : std::thread {
    DetachingThread& operator=(std::thread&& other) noexcept {
        std::thread::operator=(std::move(other));
        return *this;
    }

    ~DetachingThread() {
        if (joinable()) {
            detach();
        }
    }
};
