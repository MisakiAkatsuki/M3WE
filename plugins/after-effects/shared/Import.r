#include "AEConfig.h"
#ifndef AE_OS_WIN
#include "AE_General.r"
#endif
resource 'PiPL' (16000) {
    {
        Kind { AEGP },
#ifdef SM_MMD_IO
        Name { "MMD Importer & Exporter" },
#else
        Name { "M3WE Importer" },
#endif
        Category { "General Plugin" },
        Version { 65536 },
#ifdef AE_OS_WIN
        CodeWin64X86 { "EntryPointFunc" }
#else
        CodeMacARM64 { "EntryPointFunc" }
#endif
    }
};
