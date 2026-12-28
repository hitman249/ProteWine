/*
 * Шим xinput1_*.dll: проксирует вызовы XInput в настоящий xinputemu,
 * который лежит в payload рядом с ProgramData и грузится один раз.
 *
 * Зачем: xinputemu при первом XInput-вызове создаёт фоновый поток
 * (dinput_start -> _beginthreadex), но не держит ссылку на свой модуль.
 * Некоторые игры (например, расширение Clickteam XBOXGamepad.mfx) грузят
 * xinputN.dll через LoadLibrary и освобождают через FreeLibrary, когда
 * объект геймпада уничтожается. Wine выгружает xinputemu, а его поток
 * продолжает выполняться по уже отображённому коду и падает с page fault.
 *
 * Шим решает это так: сама игра грузит и выгружает только маленький шим,
 * а настоящий xinputemu загружается из C:\ProgramData\ProteWine\xinput\
 * payload\<arch>\ и никогда не освобождается (FreeLibrary шима лишь
 * уменьшает счётчик ссылок шима). Поток xinputemu остаётся живым до конца
 * процесса. Экспорты и их ординалы повторяют xinputemu для каждой версии
 * xinput, поэтому игры и GetProcAddress по имени/ординалу работают как с
 * настоящей DLL.
 *
 * Собирается без CRT (-nostdlib -ffreestanding), чтобы DLL зависела только
 * от KERNEL32 и не тянула api-ms-win-crt-*.
 */
typedef unsigned int DWORD;
typedef int BOOL;
typedef unsigned char BYTE;
typedef unsigned int UINT;
typedef void *HMODULE;
typedef void *HINSTANCE;
typedef void *LPVOID;
typedef const unsigned short *LPCWSTR;
typedef unsigned short *LPWSTR;
typedef struct { unsigned int a, b, c, d; } GUID;

#ifdef _WIN64
#define WAPI
#define EMU_DIR L"C:\\ProgramData\\ProteWine\\xinput\\payload\\x64\\"
#else
#define WAPI __stdcall
#define EMU_DIR L"C:\\ProgramData\\ProteWine\\xinput\\payload\\x86\\"
#endif

#define DIMP __declspec(dllimport)
DIMP unsigned int WAPI GetModuleFileNameW(void *, unsigned short *, unsigned int);
DIMP void * WAPI LoadLibraryExW(const unsigned short *, void *, unsigned int);
DIMP void * WAPI GetProcAddress(void *, const char *);
DIMP int WAPI DisableThreadLibraryCalls(void *);

/* Коды XInput при отсутствии устройства/эмулятора. */
#define ERROR_DEVICE_NOT_CONNECTED 1167u
/* LOAD_WITH_ALTERED_SEARCH_PATH: hidapi.dll ищется рядом с xinputemu в payload. */
#define LOAD_ALTERNATE 8u

typedef DWORD (WAPI *PFN_GetState)(DWORD, void *);
typedef DWORD (WAPI *PFN_SetState)(DWORD, void *);
typedef DWORD (WAPI *PFN_GetCaps)(DWORD, DWORD, void *);
typedef void (WAPI *PFN_Enable)(BOOL);
typedef DWORD (WAPI *PFN_GetBattery)(DWORD, BYTE, void *);
typedef DWORD (WAPI *PFN_GetKeystroke)(DWORD, DWORD, void *);
typedef DWORD (WAPI *PFN_GetAudio)(DWORD, LPWSTR, UINT *, LPWSTR, UINT *);
typedef DWORD (WAPI *PFN_GetDSound)(DWORD, GUID *, GUID *);

static HMODULE g_emu;
static PFN_GetState pGetState;
static PFN_GetState pGetStateEx;
static PFN_SetState pSetState;
static PFN_GetCaps pGetCaps;
static PFN_Enable pEnable;
static PFN_GetBattery pGetBattery;
static PFN_GetKeystroke pGetKeystroke;
static PFN_GetAudio pGetAudio;
static PFN_GetDSound pGetDSound;

/* Собирает путь payload\<arch>\<имя текущего шима> и грузит xinputemu. */
static void load_emu(HINSTANCE self)
{
    static const unsigned short dir[] = EMU_DIR;
    unsigned short own[260];
    unsigned short path[260];
    DWORD n, i, j, k = 0;

    if (!GetModuleFileNameW(self, own, 260)) return;
    n = 0;
    while (own[n]) n++;

    /* Имя файла без каталога: шим лежит в папке игры, а xinputemu — в payload. */
    i = n;
    while (i > 0 && own[i - 1] != 92 && own[i - 1] != 47) i--;
    if (n - i + 1 > 120) return;

    while (dir[k]) {
        path[k] = dir[k];
        k++;
    }
    for (j = i; j < n; j++) path[k++] = own[j];
    path[k] = 0;

    g_emu = LoadLibraryExW(path, (void *)0, LOAD_ALTERNATE);
    if (!g_emu) return;

    pGetState = (PFN_GetState)GetProcAddress(g_emu, "XInputGetState");
    pSetState = (PFN_SetState)GetProcAddress(g_emu, "XInputSetState");
    pGetCaps = (PFN_GetCaps)GetProcAddress(g_emu, "XInputGetCapabilities");
    pEnable = (PFN_Enable)GetProcAddress(g_emu, "XInputEnable");
    pGetBattery = (PFN_GetBattery)GetProcAddress(g_emu, "XInputGetBatteryInformation");
    pGetKeystroke = (PFN_GetKeystroke)GetProcAddress(g_emu, "XInputGetKeystroke");
    pGetAudio = (PFN_GetAudio)GetProcAddress(g_emu, "XInputGetAudioDeviceIds");
    pGetDSound = (PFN_GetDSound)GetProcAddress(g_emu, "XInputGetDSoundAudioDeviceGuids");
    pGetStateEx = (PFN_GetState)GetProcAddress(g_emu, "XInputGetStateEx");
    if (!pGetStateEx) pGetStateEx = (PFN_GetState)GetProcAddress(g_emu, (const char *)100);
}

BOOL WAPI DllMain(HINSTANCE inst, DWORD reason, LPVOID reserved)
{
    (void)reserved;
    if (reason == 1) {
        DisableThreadLibraryCalls(inst);
        load_emu(inst);
    }
    return 1;
}

DWORD WAPI XInputGetState(DWORD index, void *state)
{
    return pGetState ? pGetState(index, state) : ERROR_DEVICE_NOT_CONNECTED;
}

DWORD WAPI XInputGetStateEx(DWORD index, void *state)
{
    if (pGetStateEx) return pGetStateEx(index, state);
    return pGetState ? pGetState(index, state) : ERROR_DEVICE_NOT_CONNECTED;
}

DWORD WAPI XInputSetState(DWORD index, void *vibration)
{
    return pSetState ? pSetState(index, vibration) : ERROR_DEVICE_NOT_CONNECTED;
}

DWORD WAPI XInputGetCapabilities(DWORD index, DWORD flags, void *capabilities)
{
    return pGetCaps ? pGetCaps(index, flags, capabilities) : ERROR_DEVICE_NOT_CONNECTED;
}

void WAPI XInputEnable(BOOL enable)
{
    if (pEnable) pEnable(enable);
}

DWORD WAPI XInputGetBatteryInformation(DWORD index, BYTE type, void *info)
{
    return pGetBattery ? pGetBattery(index, type, info) : ERROR_DEVICE_NOT_CONNECTED;
}

DWORD WAPI XInputGetKeystroke(DWORD index, DWORD reserved, void *keystroke)
{
    return pGetKeystroke ? pGetKeystroke(index, reserved, keystroke) : ERROR_DEVICE_NOT_CONNECTED;
}

DWORD WAPI XInputGetAudioDeviceIds(DWORD index, LPWSTR render, UINT *renderCount,
                                   LPWSTR capture, UINT *captureCount)
{
    return pGetAudio ? pGetAudio(index, render, renderCount, capture, captureCount)
                     : ERROR_DEVICE_NOT_CONNECTED;
}

DWORD WAPI XInputGetDSoundAudioDeviceGuids(DWORD index, GUID *render, GUID *capture)
{
    return pGetDSound ? pGetDSound(index, render, capture) : ERROR_DEVICE_NOT_CONNECTED;
}
