#ifndef IVLIB_H
#define IVLIB_H
#include <stdint.h>

/* Stable, C-callable version query for freestanding ARM64 shared libraries. */
#define IVLIB_ABI_V1 1u
#define IVLIB_EXPORT __attribute__((visibility("default")))
IVLIB_EXPORT uint32_t ivlib_abi_version(void);
#endif
