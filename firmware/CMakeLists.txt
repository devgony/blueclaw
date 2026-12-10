# SPDX-License-Identifier: MIT

# The host talks to the central half only. Sources go into ZMK's `app` target,
# which already carries ZMK's include directory.
if(CONFIG_ZMK_BLUECLAW AND ((NOT CONFIG_ZMK_SPLIT) OR CONFIG_ZMK_SPLIT_ROLE_CENTRAL))
  target_sources(app PRIVATE src/blueclaw_gatt.c)
endif()
