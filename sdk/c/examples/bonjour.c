#include "ivos.h"

void _start(void) {
    static const char message[] = "Bonjour depuis le SDK ivOS !\n";
    if (ivos_abi_version() != 1)
        ivos_exit(2);
    size_t sent = 0;
    while (sent < sizeof(message) - 1) {
        int64_t count = ivos_write(IVOS_RUN_CONSOLE, message + sent, sizeof(message) - 1 - sent);
        if (count <= 0)
            ivos_exit(1);
        sent += (size_t)count;
    }
    ivos_exit(0);
}
