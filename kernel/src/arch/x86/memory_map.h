#ifndef IVOIRE_PC_MEMORY_MAP_H
#define IVOIRE_PC_MEMORY_MAP_H

#include <stdbool.h>
#include <stdint.h>

bool pc_memory_covers_image(const uint8_t *map, uint32_t map_size,
                            uint32_t image_start, uint32_t image_end);

#endif
