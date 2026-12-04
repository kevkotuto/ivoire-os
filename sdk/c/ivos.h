#ifndef IVOS_H
#define IVOS_H

#include <stddef.h>
#include <stdint.h>

/* ivOS ARM64, syscall ABI v1. console handle provided by the shell command run. */
#define IVOS_RUN_CONSOLE UINT64_C(0x10000)

/* Slot 1 is present when the shell passes a library with run --lib. */
#define IVOS_RUN_LIBRARY UINT64_C(0x10001)

/* A positive C function address, or a negative ivOS errno. */
intptr_t ivos_ivlib_symbol(uint64_t handle, const char *name, size_t length);
uint64_t ivos_abi_version(void);
/* TCP streams require a Net capability supplied by the launching process. */
int64_t ivos_tcp_socket(uint64_t net);
int64_t ivos_connect6(uint64_t socket, const uint8_t address[16], uint16_t port);
int64_t ivos_read(uint64_t handle, void *data, size_t length);
int64_t ivos_write(uint64_t handle, const void *data, size_t length);
_Noreturn void ivos_exit(int status);

#endif
