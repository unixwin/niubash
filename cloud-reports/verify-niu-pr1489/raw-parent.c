// Run only the two changed tests in a child that inherits a raw input buffer.
// Supply the Windows path of the compiled console_check test executable.
#include <windows.h>
#include <process.h>
#include <stdio.h>

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    HANDLE input = CreateFileA("CONIN$", GENERIC_READ | GENERIC_WRITE,
                               FILE_SHARE_READ | FILE_SHARE_WRITE, NULL,
                               OPEN_EXISTING, 0, NULL);
    DWORD saved, observed;
    if (input == INVALID_HANDLE_VALUE || !GetConsoleMode(input, &saved)) return 3;
    DWORD raw = saved & ~(ENABLE_ECHO_INPUT | ENABLE_LINE_INPUT | ENABLE_PROCESSED_INPUT);
    int rc = 4;
    if (SetConsoleMode(input, raw) && GetConsoleMode(input, &observed) && observed == raw) {
        printf("parent saved=0x%04lx raw=0x%04lx\n", saved, observed);
        fflush(stdout);
        rc = (int)_spawnl(_P_WAIT, argv[1], argv[1], "--test-threads=1", "--nocapture",
                          "issue1129_capture_sanitizes_a_stdin_baseline",
                          "issue1129_prepare_prompt_read_clears_vt_input", NULL);
    }
    if (!SetConsoleMode(input, saved)) rc = 5;
    CloseHandle(input);
    return rc;
}
