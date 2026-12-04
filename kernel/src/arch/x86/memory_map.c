#include "memory_map.h"

enum {
    MAP_SIZE_LIMIT = 64 * 1024,
    ENTRY_SIZE_FIELD = 4,
    ENTRY_MIN_PAYLOAD = 20,
    REGION_AVAILABLE = 1,
};

static uint32_t read_u32(const uint8_t *bytes)
{
    return (uint32_t)bytes[0] | ((uint32_t)bytes[1] << 8) |
           ((uint32_t)bytes[2] << 16) | ((uint32_t)bytes[3] << 24);
}

static uint64_t read_u64(const uint8_t *bytes)
{
    return read_u32(bytes) | ((uint64_t)read_u32(bytes + 4) << 32);
}

bool pc_memory_covers_image(const uint8_t *map, uint32_t map_size,
                            uint32_t image_start, uint32_t image_end)
{
    if (!map || map_size == 0 || map_size > MAP_SIZE_LIMIT || image_start >= image_end)
        return false;

    // Entries may be unsorted. Each full scan extends the covered prefix by at
    // least one region or stops. Even when coverage is complete, finish the
    // scan so that a later reserved entry or malformed entry can veto it.
    uint64_t covered_end = image_start;
    while (covered_end < image_end) {
        uint64_t previous_end = covered_end;
        uint32_t offset = 0;
        while (offset < map_size) {
            uint32_t remaining = map_size - offset;
            if (remaining < ENTRY_SIZE_FIELD)
                return false;
            uint32_t size = read_u32(map + offset);
            if (size < ENTRY_MIN_PAYLOAD || size > remaining - ENTRY_SIZE_FIELD)
                return false;

            const uint8_t *entry = map + offset + ENTRY_SIZE_FIELD;
            offset += ENTRY_SIZE_FIELD + size;
            uint64_t base = read_u64(entry);
            uint64_t length = read_u64(entry + 8);
            if (length > UINT64_MAX - base)
                return false;
            if (length == 0)
                continue;

            uint64_t end = base + length;
            uint32_t type = read_u32(entry + 16);
            if (type != REGION_AVAILABLE && base < image_end && end > image_start)
                return false;
            if (type == REGION_AVAILABLE && base <= covered_end && end > covered_end)
                covered_end = end;
        }
        if (covered_end == previous_end)
            return false;
    }
    return true;
}
