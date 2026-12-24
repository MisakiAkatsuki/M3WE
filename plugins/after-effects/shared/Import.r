#include "AEConfig.h"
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
        CodeWin64X86 { "EntryPointFunc" }
    }
};
