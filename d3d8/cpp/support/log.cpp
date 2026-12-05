
#include "winheader.h"
#include "log.h"

#include <cstdarg>
#include <cstring>
#include <cstdio>
#include <string>


namespace LOG {

    static HANDLE handle = INVALID_HANDLE_VALUE;


    bool open(const char* filename) {
        close();

        const std::string previous = std::string(filename) + ".1";
        MoveFileExA(filename, previous.c_str(), MOVEFILE_REPLACE_EXISTING);
        // If rotation fails, append so the last run's diagnostics are still available.
        handle = CreateFile(filename, FILE_APPEND_DATA, FILE_SHARE_READ, NULL, OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);

        if (handle == INVALID_HANDLE_VALUE) {
            char errormsg[512] = "\0";
            FormatMessage(FORMAT_MESSAGE_FROM_SYSTEM, NULL, GetLastError(), 0, errormsg, sizeof(errormsg), NULL);
            std::printf("LOG: cannot open log file %s: %s\n", filename, errormsg);
            fflush(stdout);
        }

        return handle != INVALID_HANDLE_VALUE;
    }

    std::size_t write(const char* str) {
        std::size_t sz = 0;
        DWORD written;

        if (handle != INVALID_HANDLE_VALUE) {
            if (str) {
                sz = std::strlen(str);
                BOOL result = WriteFile(handle, str, (DWORD)sz, &written, NULL);

                if (!result) {
                    char errormsg[512] = "\0";
                    FormatMessage(FORMAT_MESSAGE_FROM_SYSTEM, 0, GetLastError(), 0, errormsg, sizeof(errormsg), 0);
                    std::printf("LOG: write error: %s\n", errormsg);
                }
            }
        }

        return sz;
    }

    std::size_t logline(const char* fmt, ...) {
        char buf[4096] = "\0";
        std::size_t result = 0;

        va_list args;
        va_start(args, fmt);

        if (fmt) {
            result = std::vsnprintf(buf, sizeof(buf) - 4, fmt, args);
            // The return value can exceed the buffer length when the message is truncated.
            std::strcat(buf, "\r\n");
        } else {
            result = 4;
            std::strcpy(buf, "LOG::log(null)\r\n");
        }

        write(buf);

        va_end(args);
        return result;
    }

    std::size_t winerror(const char* fmt, ...) {
        char buf[4096] = "\0";
        std::size_t result = 0;
        auto errorCode = GetLastError();

        va_list args;
        va_start(args, fmt);

        if (fmt) {
            result = std::vsnprintf(buf, sizeof(buf) - 4, fmt, args);
        } else {
            result = 4;
            std::strcpy(buf, "LOG::winerror(null)");
        }

        std::strcat(buf + std::strlen(buf), ": ");
        auto bufUsed = std::strlen(buf);
        FormatMessage(FORMAT_MESSAGE_FROM_SYSTEM, 0, errorCode, 0, buf + bufUsed, static_cast<DWORD>(sizeof(buf) - (bufUsed + 2)), 0);
        std::strcat(buf + std::strlen(buf), "\r\n");

        write(buf);

        va_end(args);
        return result;
    }

    void flush() {
        FlushFileBuffers(handle);
    }

    void close() {
        if (handle != INVALID_HANDLE_VALUE) {
            CloseHandle(handle);
        }

        handle = INVALID_HANDLE_VALUE;
    }

}

extern "C" void __cdecl mge_log_panic(const char* message) noexcept {
    LOG::write(message);
    LOG::write("\r\n");
    LOG::flush();
}
