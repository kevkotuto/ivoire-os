#include "memory_map.h"

#include <assert.h>
#include <stddef.h>

enum { START = 0x100000, MIDDLE = 0x105000, END = 0x10a000 };

static void write_le(uint8_t *bytes, uint64_t value, uint32_t width)
{
    for (uint32_t i = 0; i < width; ++i) {
        bytes[i] = (uint8_t)value;
        value >>= 8;
    }
}

static uint32_t entry(uint8_t *bytes, uint32_t extra, uint64_t base, uint64_t length,
                      uint32_t type)
{
    write_le(bytes, 20 + extra, 4);
    write_le(bytes + 4, base, 8);
    write_le(bytes + 12, length, 8);
    write_le(bytes + 20, type, 4);
    return 24 + extra;
}

int main(void)
{
    // Exercise unaligned entries and extended payloads in reverse range order.
    uint8_t buffer[128] = {0};
    uint8_t *map = buffer + 1;
    uint32_t first = entry(map, 3, MIDDLE, END - MIDDLE, 1);
    uint32_t size = first + entry(map + first, 0, START, MIDDLE - START, 1);
    assert(pc_memory_covers_image(map, size, START, END));
    assert(!pc_memory_covers_image(map, size, START, END + 1));
    assert(!pc_memory_covers_image(map, size, START - 1, END));
    assert(!pc_memory_covers_image(map, size, START, START));
    entry(map + first, 0, START, MIDDLE - START - 1, 1);
    assert(!pc_memory_covers_image(map, size, START, END));

    size = entry(map, 0, START, END - START, 1);
    uint32_t all = size + entry(map + size, 0, MIDDLE, 1, 5);
    assert(!pc_memory_covers_image(map, all, START, END));
    entry(map + size, 0, MIDDLE, 1, 0xdead);
    assert(!pc_memory_covers_image(map, all, START, END));
    entry(map + size, 0, START - 1, 1, 2);
    assert(pc_memory_covers_image(map, all, START, END));
    entry(map + size, 0, END, 1, 2);
    assert(pc_memory_covers_image(map, all, START, END));
    entry(map + size, 0, MIDDLE, 0, 2);
    assert(pc_memory_covers_image(map, all, START, END));

    entry(map + size, 0, (UINT64_C(1) << 32) + START, END - START, 2);
    assert(pc_memory_covers_image(map, all, START, END));
    entry(map + size, 0, UINT64_MAX - 7, 8, 1);
    assert(!pc_memory_covers_image(map, all, START, END));
    entry(map, 0, START, UINT64_C(1) << 32, 1);
    assert(pc_memory_covers_image(map, size, START, END));
    entry(map, 0, (UINT64_C(1) << 32) + START, END - START, 1);
    assert(!pc_memory_covers_image(map, size, START, END));

    entry(map, 0, START, END - START, 1);
    assert(!pc_memory_covers_image(map, 0, START, END));
    assert(!pc_memory_covers_image(map, 65537, START, END));
    assert(!pc_memory_covers_image(NULL, size, START, END));
    assert(!pc_memory_covers_image(map, size - 1, START, END));
    assert(!pc_memory_covers_image(map, size + 1, START, END));
    write_le(map + size, 19, 4);
    assert(!pc_memory_covers_image(map, all, START, END));
    write_le(map + size, UINT32_MAX, 4);
    assert(!pc_memory_covers_image(map, all, START, END));
    return 0;
}
