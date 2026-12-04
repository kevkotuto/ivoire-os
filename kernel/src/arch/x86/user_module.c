#include "user_module.h"
#include "memory_map.h"

extern uint8_t image_start[], stack_top[], user_text_backing[];

static bool disjoint(uint32_t start, uint32_t end, uint32_t other, uint32_t other_end)
{
    return end <= other || start >= other_end;
}

uint32_t pc_prepare_user(const uint8_t *multiboot)
{
    if ((u32(multiboot) & 8) == 0 || u32(multiboot + 20) != 1)
        return 0;
    uint32_t map_size = u32(multiboot + 44);
    uint32_t map = u32(multiboot + 48);
    uint32_t descriptor = u32(multiboot + 24);
    uint32_t info = (uint32_t)(uintptr_t)multiboot;
    uint32_t kernel = (uint32_t)(uintptr_t)image_start;
    uint32_t kernel_end = (uint32_t)(uintptr_t)stack_top;
    if (descriptor == 0 || descriptor > UINT32_MAX - 16 ||
        !disjoint(descriptor, descriptor + 16, kernel, kernel_end) ||
        !disjoint(descriptor, descriptor + 16, info, info + 52) ||
        !disjoint(descriptor, descriptor + 16, map, map + map_size) ||
        !pc_memory_covers_image((const uint8_t *)(uintptr_t)map, map_size, descriptor, descriptor + 16))
        return 0;
    const uint8_t *module = (const uint8_t *)(uintptr_t)descriptor;
    uint32_t start = u32(module), end = u32(module + 4);
    if (start == 0 || end <= start || end - start > PC_USER_MAX_MODULE ||
        !disjoint(start, end, kernel, kernel_end) || !disjoint(start, end, info, info + 52) ||
        !disjoint(start, end, map, map + map_size) || !disjoint(start, end, descriptor, descriptor + 16) ||
        !pc_memory_covers_image((const uint8_t *)(uintptr_t)map, map_size, start, end))
        return 0;
#ifdef PC_MACHO_USER
    return pc_macho_load((const uint8_t *)(uintptr_t)start, end - start, user_text_backing);
#else
    return pc_pe_load((const uint8_t *)(uintptr_t)start, end - start, user_text_backing);
#endif
}
