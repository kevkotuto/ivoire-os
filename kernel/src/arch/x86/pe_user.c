#include "user_module.h"

enum {
    PAGE = 4096,
    FILE_ALIGN = 512,
    COFF_SIZE = 24, // signature PE et en-tête COFF
    OPTIONAL_SIZE = 240,
    SECTION_SIZE = 40,
};

// Profil d'amorçage fixe : une seule section de code, aucun autre mappage PE.
uint32_t pc_pe_load(const uint8_t *file, uint32_t size, uint8_t *text)
{
    if (size < 64 || size > PC_USER_MAX_MODULE || u16(file) != 0x5a4d)
        return 0;
    uint32_t pe_offset = u32(file + 60);
    const uint32_t headers_size = COFF_SIZE + OPTIONAL_SIZE + SECTION_SIZE;
    if (pe_offset < 64 || pe_offset > size || headers_size > size - pe_offset)
        return 0;
    const uint8_t *pe = file + pe_offset;
    const uint16_t flags = u16(pe + 22);
    if (u32(pe) != 0x00004550 || u16(pe + 4) != 0x8664 || u16(pe + 6) != 1 ||
        u32(pe + 12) != 0 || u32(pe + 16) != 0 || u16(pe + 20) != OPTIONAL_SIZE ||
        (flags & 3) != 3 || (flags & ~0x23) != 0)
        return 0;
    const uint8_t *optional = pe + COFF_SIZE;
    uint32_t entry = u32(optional + 16);
    uint32_t headers = u32(optional + 60);
    if (u16(optional) != 0x20b || u32(optional + 8) != 0 || u32(optional + 12) != 0 ||
        u32(optional + 20) != PAGE || u32(optional + 24) != PC_USER_TEXT - PAGE ||
        u32(optional + 28) != 0 || u32(optional + 32) != PAGE ||
        u32(optional + 36) != FILE_ALIGN || u32(optional + 56) != 2 * PAGE ||
        headers < pe_offset + headers_size || headers > size || headers % FILE_ALIGN != 0 ||
        u32(optional + 108) != 16 || !zero(optional + 112, 16 * 8))
        return 0;
    const uint8_t *section = optional + OPTIONAL_SIZE;
    uint32_t virtual_size = u32(section + 8);
    uint32_t raw_size = u32(section + 16);
    uint32_t raw = u32(section + 20);
    if (u32(section) != 0x7865742e || u32(section + 4) != 't' ||
        virtual_size == 0 || virtual_size > PC_USER_TEXT_LIMIT ||
        u32(section + 12) != PAGE || u32(section + 36) != 0x60000020 ||
        raw != headers || raw_size == 0 || raw_size > PAGE || raw_size % FILE_ALIGN != 0 ||
        raw_size != size - raw || raw_size < virtual_size || u32(optional + 4) != raw_size ||
        !zero(section + 24, 12) || entry < PAGE || entry - PAGE >= virtual_size)
        return 0;
    for (uint32_t i = 0; i < virtual_size; i++)
        text[i] = file[raw + i];
    return PC_USER_TEXT + entry - PAGE;
}
