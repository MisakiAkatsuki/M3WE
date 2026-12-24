// The AE command and live refresh also work without the MediaCore importer.
#include "Project.hpp"

extern "C" __declspec(dllexport) A_Err EntryPointFunc(SPBasicSuite *sp, A_long, A_long,
        AEGP_PluginID id, AEGP_GlobalRefcon*) {
    try {
        project_link::init(sp, id);
        return A_Err_NONE;
    } catch (...) {
        return A_Err_GENERIC;
    }
}
