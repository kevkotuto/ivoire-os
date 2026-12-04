#include "ivlib.h"
#include "ivos.h"

typedef uint32_t (*version_fn)(void);
typedef uint32_t (*rgb_fn)(uint8_t, uint8_t, uint8_t);

void _start(void) {
    const intptr_t version = ivos_ivlib_symbol(IVOS_RUN_LIBRARY, "ivlib_abi_version", 17);
    if (version <= 0 || ((version_fn)version)() != IVLIB_ABI_V1)
        ivos_exit(2);
    const intptr_t rgb = ivos_ivlib_symbol(IVOS_RUN_LIBRARY, "ivlib_rgb", 9);
    if (rgb <= 0 || ((rgb_fn)rgb)(0x12, 0x34, 0x56) != 0x123456)
        ivos_exit(3);
    static const char result[] = "ivlib_rgb OK\n";
    ivos_write(IVOS_RUN_CONSOLE, result, sizeof(result) - 1);
    ivos_exit(0);
}
