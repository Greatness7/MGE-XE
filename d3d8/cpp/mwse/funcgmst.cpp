
#include "mge/mwbridge.h"
#include "funcgmst.h"



MWSEINSTRUCTION_DECLARE_VTABLE(mwseGetGS)

// GetGS <long gmst_id> -> returns <long/float value>, or 0 for an id outside the GMST table
bool mwseGetGS::execute(mwseInstruction* _this) {
    VMLONG Arg1;
    VMREGTYPE ret = 0;

    if (!_this->vmPop(&Arg1)) { return false; }

    void* gmst = MWBridge::get()->getGMSTPointer(Arg1);
    if (gmst) {
        ret = *(VMREGTYPE*)gmst;
    }

    return _this->vmPush(ret);
}


MWSEINSTRUCTION_DECLARE_VTABLE(mwseSetGS)

// SetGS <long gmst_id> <long/float value>, which skips an id outside the GMST table
bool mwseSetGS::execute(mwseInstruction* _this) {
    VMLONG Arg1;
    VMLONG Arg2;

    if (!_this->vmPop(&Arg1)) { return false; }
    if (!_this->vmPop(&Arg2)) { return false; }

    void* gmst = MWBridge::get()->getGMSTPointer(Arg1);
    if (gmst) {
        *(VMLONG*)gmst = Arg2;
    }

    return true;
}
