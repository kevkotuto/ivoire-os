#include "ivlib.h"

uint32_t ivlib_abi_version(void) {
    return IVLIB_ABI_V1;
}

IVLIB_EXPORT uint32_t ivlib_rgb(uint8_t red, uint8_t green, uint8_t blue) {
    return ((uint32_t)red << 16) | ((uint32_t)green << 8) | blue;
}
