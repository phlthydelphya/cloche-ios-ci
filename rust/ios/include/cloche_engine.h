/* C ABI of rust/ios/src/lib.rs. Change both together. */
#pragma once

#include <stdbool.h>

/* Crypto known answers, an MLS group of one, and the session layer. */
bool cloche_self_check(void);

/* An encrypted two-member call inside this process, through libwebrtc.
 * Blocks for a few seconds: call it off the main thread. */
bool cloche_media_check(void);
