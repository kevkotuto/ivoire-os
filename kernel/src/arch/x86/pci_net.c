#include <stdint.h>

enum {
    PCI_CONFIG_ADDRESS = 0xcf8,
    PCI_CONFIG_DATA = 0xcfc,
    PCI_ID = 0x00,
    PCI_CLASS = 0x08,
    PCI_HEADER = 0x0c,
    PCI_BRIDGE_BUSES = 0x18,
    PCI_CLASS_ETHERNET = 0x0200,
    PCI_CLASS_PCI_BRIDGE = 0x0604,
    PCI_BUS_COUNT = 256,
    PCI_DEVICE_COUNT = 32,
    PCI_FUNCTION_COUNT = 8,
    VIRTIO_NET_MODERN_ID = 0x10411af4,
};

static uint32_t pci_read(uint32_t bus, uint32_t device, uint32_t function,
                         uint32_t offset)
{
    uint32_t address = 0x80000000u | (bus << 16) | (device << 11) |
                       (function << 8) | offset;
    uint32_t value;
    __asm__ volatile("outl %0, %w1" : : "a"(address), "d"(PCI_CONFIG_ADDRESS));
    __asm__ volatile("inl %w1, %0" : "=a"(value) : "d"(PCI_CONFIG_DATA));
    return value;
}

// Early boot owns the configuration address selector exclusively. Walk segment
// zero from bus zero through firmware-configured PCI-to-PCI bridges. Other
// roots, unconfigured bridges, and legacy virtio IDs are outside this probe.
unsigned int pc_has_virtio_net(void)
{
    uint8_t buses[PCI_BUS_COUNT];
    uint32_t queued[PCI_BUS_COUNT / 32] = {1};
    unsigned int count = 1;
    buses[0] = 0;

    for (unsigned int index = 0; index < count; ++index) {
        uint32_t bus = buses[index];
        for (uint32_t device = 0; device < PCI_DEVICE_COUNT; ++device) {
            uint32_t functions = 1;
            for (uint32_t function = 0; function < functions; ++function) {
                uint32_t id = pci_read(bus, device, function, PCI_ID);
                if ((id & 0xffff) == 0xffff)
                    continue;

                uint32_t class = pci_read(bus, device, function, PCI_CLASS) >> 16;
                if (id == VIRTIO_NET_MODERN_ID && class == PCI_CLASS_ETHERNET)
                    return 1;

                if (function != 0 && class != PCI_CLASS_PCI_BRIDGE)
                    continue;
                uint32_t header = (pci_read(bus, device, function, PCI_HEADER) >> 16) & 0xff;
                if (function == 0 && (header & 0x80))
                    functions = PCI_FUNCTION_COUNT;
                if (class != PCI_CLASS_PCI_BRIDGE || (header & 0x7f) != 1)
                    continue;

                uint32_t route = pci_read(bus, device, function, PCI_BRIDGE_BUSES);
                uint32_t secondary = (route >> 8) & 0xff;
                uint32_t subordinate = (route >> 16) & 0xff;
                if ((route & 0xff) != bus || secondary == 0 || secondary > subordinate)
                    continue;

                uint32_t bit = 1u << (secondary % 32);
                if (queued[secondary / 32] & bit)
                    continue;
                queued[secondary / 32] |= bit;
                // Each bus can enter the queue once, even if bridges form a cycle.
                buses[count++] = (uint8_t)secondary;
            }
        }
    }
    return 0;
}
