// airlink.exe in Konrul's zip (0.5.6 on): AirLink before 0.5.6 updated a zip install by unpacking
// the new zip over its folder and starting airlink.exe. This starts konrul.exe beside it with the
// same arguments; Konrul removes this file once it runs.
#include <windows.h>
#include <wchar.h>

int WINAPI wWinMain(HINSTANCE instance, HINSTANCE previous, PWSTR args, int show) {
    (void)instance;
    (void)previous;
    (void)show;
    static wchar_t exe[MAX_PATH], line[32768];
    DWORD n = GetModuleFileNameW(NULL, exe, MAX_PATH);
    wchar_t* slash = wcsrchr(exe, L'\\');
    if (n == 0 || n >= MAX_PATH - 16 || !slash) return 1;
    wcscpy(slash + 1, L"konrul.exe");
    _snwprintf(line, 32767, L"\"%ls\" %ls", exe, args ? args : L"");
    STARTUPINFOW si = {.cb = sizeof si};
    PROCESS_INFORMATION pi;
    if (!CreateProcessW(exe, line, NULL, NULL, FALSE, 0, NULL, NULL, &si, &pi)) return 1;
    CloseHandle(pi.hThread);
    CloseHandle(pi.hProcess);
    return 0;
}
