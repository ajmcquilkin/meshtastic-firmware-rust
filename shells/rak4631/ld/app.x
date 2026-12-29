/* RAK4631 nRF52840 1 MiB. Adafruit nRF52 + S140 occupy 0x0..0x26000 and 0xF4000..0x100000.
   embassy-boot sits in the Adafruit application slot; ACTIVE/DFU are swapped by that bootloader.
   DFU is one 4 KiB NVMC page larger than ACTIVE, as embassy-boot requires.
   Named app.x so GNU ld INCLUDE memory.x cannot pick this file up from the workspace cwd
   when linking the bootloader (which must live at 0x26000, not FLASH at 0x2D000). */
MEMORY
{
  BOOTLOADER                        : ORIGIN = 0x00026000, LENGTH = 24K
  BOOTLOADER_STATE                  : ORIGIN = 0x0002C000, LENGTH = 4K
  FLASH                             : ORIGIN = 0x0002D000, LENGTH = 392K
  DFU                               : ORIGIN = 0x0008F000, LENGTH = 396K
  RAM                         (rwx) : ORIGIN = 0x20000000, LENGTH = 256K
}

__bootloader_state_start = ORIGIN(BOOTLOADER_STATE);
__bootloader_state_end = ORIGIN(BOOTLOADER_STATE) + LENGTH(BOOTLOADER_STATE);

__bootloader_active_start = ORIGIN(FLASH);
__bootloader_active_end = ORIGIN(FLASH) + LENGTH(FLASH);

__bootloader_dfu_start = ORIGIN(DFU);
__bootloader_dfu_end = ORIGIN(DFU) + LENGTH(DFU);
