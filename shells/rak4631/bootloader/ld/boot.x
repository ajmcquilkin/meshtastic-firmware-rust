/* Same map as ../ld/app.x. Bootloader image is linked at 0x26000 (Adafruit S140 APP_CODE_BASE).
   FLASH is the boot image; ACTIVE is the slot BootLoader::load jumps to. RAM starts at
   0x20010000 so a still-resident S140 does not collide with the bootloader stack. */
MEMORY
{
  FLASH                             : ORIGIN = 0x00026000, LENGTH = 24K
  BOOTLOADER_STATE                  : ORIGIN = 0x0002C000, LENGTH = 4K
  ACTIVE                            : ORIGIN = 0x0002D000, LENGTH = 392K
  DFU                               : ORIGIN = 0x0008F000, LENGTH = 396K
  RAM                         (rwx) : ORIGIN = 0x20010000, LENGTH = 64K
}

/* DeviceConfig persist: 0xF2000..0xF3000. Same map as ../ld/app.x. */
__config_flash_start = 0x000F2000;
__config_flash_end = 0x000F3000;

__bootloader_state_start = ORIGIN(BOOTLOADER_STATE);
__bootloader_state_end = ORIGIN(BOOTLOADER_STATE) + LENGTH(BOOTLOADER_STATE);

__bootloader_active_start = ORIGIN(ACTIVE);
__bootloader_active_end = ORIGIN(ACTIVE) + LENGTH(ACTIVE);

__bootloader_dfu_start = ORIGIN(DFU);
__bootloader_dfu_end = ORIGIN(DFU) + LENGTH(DFU);
