#ifndef IVOIRE_PC_USER_MODULE_H
#define IVOIRE_PC_USER_MODULE_H

#define PC_USER_TEXT 0x401000
#define PC_USER_STACK 0x403000
#define PC_USER_STACK_TOP (PC_USER_STACK + 4096)
#define PC_USER_TEXT_LIMIT 0xff8
#define PC_USER_RETURN (PC_USER_TEXT + PC_USER_TEXT_LIMIT)
#define PC_USER_CS 0x23
#define PC_USER_SS 0x2b
#define PC_TSS_SELECTOR 0x30
#define PC_EXIT_VECTOR 0x80
#define PC_USER_PAGE 4096
#define PC_USER_MAX_MODULE (32 * 1024)

#ifdef PC_MACHO_USER
#define PC_USER_FORMAT "Mach-O"
#else
#define PC_USER_FORMAT "PE"
#endif

#ifndef __ASSEMBLER__
#include <stdbool.h>
#include <stdint.h>

static inline uint16_t u16(const uint8_t *p)
{
    return (uint16_t)p[0] | ((uint16_t)p[1] << 8);
}

static inline uint32_t u32(const uint8_t *p)
{
    return u16(p) | ((uint32_t)u16(p + 2) << 16);
}

static inline uint64_t u64(const uint8_t *p)
{
    return u32(p) | ((uint64_t)u32(p + 4) << 32);
}

static inline bool zero(const uint8_t *p, uint32_t n)
{
    for (uint32_t i = 0; i < n; i++)
        if (p[i] != 0)
            return false;
    return true;
}

uint32_t pc_pe_load(const uint8_t *file, uint32_t size, uint8_t *text);
uint32_t pc_macho_load(const uint8_t *file, uint32_t size, uint8_t *text);
uint32_t pc_prepare_user(const uint8_t *multiboot);
#endif

#endif
