#include "AEConfig.h"
#include "AE_EffectVers.h"
#ifndef AE_OS_WIN
#include "AE_General.r"
#endif
resource 'PiPL' (16000) {
    {
        Kind { AEEffect },
#ifdef SM_MMD_IO
        Name { "MMD Link" },
#else
        Name { "M3WE Link" },
#endif
        Category { "SUNRISE MOON" },
#ifdef AE_OS_WIN
        CodeWin64X86 { "EffectMain" },
#else
        CodeMacARM64 { "EffectMain" },
#endif
        AE_PiPL_Version { 2, 0 },
        AE_Effect_Spec_Version { PF_PLUG_IN_VERSION, PF_PLUG_IN_SUBVERS },
        AE_Effect_Version { 525829 },
        AE_Effect_Info_Flags { 0 },
        AE_Effect_Global_OutFlags { 0x06000004 },
        AE_Effect_Global_OutFlags_2 { 0x0a00140e },
#ifdef SM_MMD_IO
        AE_Effect_Match_Name { "SM MMD Importer" },
#else
        AE_Effect_Match_Name { "SM M3WE" },
#endif
        AE_Reserved_Info { 0 }
    }
};
