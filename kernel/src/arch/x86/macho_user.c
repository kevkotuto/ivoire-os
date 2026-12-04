#include "user_module.h"

// Structures du format Mach-O et état de fil x86_64 publiés par Apple.
// Ce profil charge uniquement __TEXT.__text à son adresse fixe.
enum {
    MACH_HEADER = 32,
    LC_SYMTAB = 0x02,
    LC_UNIXTHREAD = 0x05,
    LC_SEGMENT_64 = 0x19,
    LC_UUID = 0x1b,
    LC_SOURCE_VERSION = 0x2a,
    SEGMENT_SIZE = 72,
    SECTION_SIZE = 80,
    THREAD_RIP = 144,
};

static bool name_is(const uint8_t *field, const char *name)
{
    for (unsigned i = 0; i < 16; i++) {
        if (field[i] != (uint8_t)name[i])
            return false;
        if (name[i] == 0)
            return zero(field + i, 16 - i);
    }
    return false;
}

static bool symbols_are_defined(const uint8_t *file, uint32_t size, const uint8_t *table)
{
    uint32_t symbols = u32(table + 8);
    uint32_t count = u32(table + 12);
    uint32_t strings = u32(table + 16);
    uint32_t length = u32(table + 20);
    if (symbols != PC_USER_PAGE || count == 0 || count > (size - symbols) / 16 ||
        strings != symbols + count * 16 || length == 0 || length != size - strings ||
        file[size - 1] != 0)
        return false;
    for (uint32_t i = 0; i < count; i++) {
        const uint8_t *symbol = file + symbols + i * 16;
        uint8_t type = symbol[4] & 0xfe; // écarter N_EXT, ne tolérer que N_ABS et N_SECT
        if (u32(symbol) >= length || !((type == 0x02 && symbol[5] <= 1) ||
                                      (type == 0x0e && symbol[5] == 1)))
            return false;
    }
    return true;
}

uint32_t pc_macho_load(const uint8_t *file, uint32_t size, uint8_t *text)
{
    if (size <= PC_USER_PAGE || size > 2 * PC_USER_PAGE ||
        u32(file) != 0xfeedfacf || u32(file + 4) != 0x01000007 ||
        u32(file + 8) != 3 || u32(file + 12) != 2 || // x86_64 ALL, MH_EXECUTE
        u32(file + 24) != 1 || u32(file + 28) != 0) // seul MH_NOUNDEFS est pris en charge
        return 0;
    uint32_t count = u32(file + 16);
    uint32_t commands_end = u32(file + 20);
    if (count == 0 || count > 16 || commands_end > PC_USER_TEXT_LIMIT - MACH_HEADER)
        return 0;
    commands_end += MACH_HEADER;
    uint32_t cursor = MACH_HEADER;
    uint32_t entry = 0, section_offset = 0, section_length = 0;
    enum { PAGEZERO = 1, TEXT = 2, LINKEDIT = 4, THREAD = 8, SYMBOLS = 16, UUID = 32, SOURCE = 64 };
    const unsigned required = PAGEZERO | TEXT | LINKEDIT | THREAD | SYMBOLS;
    unsigned found = 0;
    for (uint32_t i = 0; i < count; i++) {
        if (commands_end - cursor < 8)
            return 0;
        const uint8_t *cmd = file + cursor;
        uint32_t length = u32(cmd + 4);
        if (length < 8 || length % 8 != 0 || length > commands_end - cursor)
            return 0;
        cursor += length;
        unsigned bit;
        switch (u32(cmd)) {
        case LC_SEGMENT_64: {
            if (length < SEGMENT_SIZE || u32(cmd + 68) != 0)
                return 0;
            uint64_t addr = u64(cmd + 24), memsize = u64(cmd + 32);
            uint64_t offset = u64(cmd + 40), filesize = u64(cmd + 48);
            uint32_t maxprot = u32(cmd + 56), prot = u32(cmd + 60), sections = u32(cmd + 64);
            if (name_is(cmd + 8, "__PAGEZERO")) {
                if (length != SEGMENT_SIZE || addr != 0 || memsize != PC_USER_TEXT ||
                    offset != 0 || filesize != 0 || maxprot != 0 || prot != 0 || sections != 0)
                    return 0;
                bit = PAGEZERO;
            } else if (name_is(cmd + 8, "__TEXT")) {
                if (length != SEGMENT_SIZE + SECTION_SIZE || addr != PC_USER_TEXT ||
                    memsize != PC_USER_PAGE || offset != 0 || filesize != PC_USER_PAGE ||
                    maxprot != 5 || prot != 5 || sections != 1)
                    return 0;
                const uint8_t *sect = cmd + SEGMENT_SIZE;
                section_offset = u32(sect + 48);
                uint64_t bytes = u64(sect + 40);
                uint32_t align = u32(sect + 52);
                if (!name_is(sect, "__text") || !name_is(sect + 16, "__TEXT") ||
                    section_offset < commands_end || section_offset >= PC_USER_TEXT_LIMIT ||
                    bytes == 0 || bytes > PC_USER_TEXT_LIMIT - section_offset ||
                    u64(sect + 32) != PC_USER_TEXT + section_offset ||
                    align > 12 || section_offset % (1u << align) != 0 ||
                    u32(sect + 56) != 0 || u32(sect + 60) != 0 ||
                    u32(sect + 64) != 0x80000400 || !zero(sect + 68, 12))
                    return 0;
                section_length = (uint32_t)bytes;
                bit = TEXT;
            } else if (name_is(cmd + 8, "__LINKEDIT")) {
                if (length != SEGMENT_SIZE || addr != PC_USER_TEXT + PC_USER_PAGE ||
                    memsize != PC_USER_PAGE || offset != PC_USER_PAGE ||
                    filesize != size - PC_USER_PAGE || maxprot != 1 || prot != 1 || sections != 0)
                    return 0;
                bit = LINKEDIT;
            } else {
                return 0;
            }
            break;
        }
        case LC_UNIXTHREAD:
            if (length != 184 || u32(cmd + 8) != 4 || u32(cmd + 12) != 42 ||
                !zero(cmd + 16, THREAD_RIP - 16) || u32(cmd + THREAD_RIP + 4) != 0 ||
                !zero(cmd + THREAD_RIP + 8, 32))
                return 0;
            entry = u32(cmd + THREAD_RIP);
            bit = THREAD;
            break;
        case LC_SYMTAB:
            if (length != 24 || !symbols_are_defined(file, size, cmd))
                return 0;
            bit = SYMBOLS;
            break;
        case LC_UUID:
            if (length != 24)
                return 0;
            bit = UUID;
            break;
        case LC_SOURCE_VERSION:
            if (length != 16)
                return 0;
            bit = SOURCE;
            break;
        default:
            return 0; // dyld, dylibs, imports, relocations et autres formes restent exclus.
        }
        if ((found & bit) != 0)
            return 0;
        found |= bit;
    }
    uint32_t begin = PC_USER_TEXT + section_offset;
    if (cursor != commands_end || (found & required) != required ||
        entry < begin || entry - begin >= section_length)
        return 0;
    for (uint32_t i = 0; i < section_length; i++)
        text[section_offset + i] = file[section_offset + i];
    return entry;
}
