/* C ABI of rust/ios (src/lib.rs and src/video.rs). Change both together.
 * Strings the engine returns are freed with cloche_string_free. Codes and
 * room event lines are rust/android's (step_code, end_code, room::line). */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct ClocheDoor ClocheDoor;
typedef struct ClocheVideo ClocheVideo;

/* Called on the walk's thread: a step code, or one room event line (valid only
 * for the call). */
typedef void (*ClocheStepFn)(void *context, int32_t step);
typedef void (*ClocheRoomFn)(void *context, const char *line);
/* A file's bytes: its id, where they start in the file, and the bytes (valid only for the call). */
typedef void (*ClocheFileFn)(void *context, const char *fid, uint64_t at, const uint8_t *bytes, size_t len);

/* Crypto known answers, an MLS group of one, and the session layer. */
bool cloche_self_check(void);

/* An encrypted two-member call inside this process, through libwebrtc.
 * Blocks for a few seconds: call it off the main thread. */
bool cloche_media_check(void);

void cloche_string_free(char *s);

bool cloche_is_invite(const char *link);
bool cloche_is_room_link(const char *link);
char *cloche_room_name(const char *link);
char *cloche_with_room_name(const char *link, const char *name);
char *cloche_clean_room_name(const char *name);
/* Blocks on the network: off the main thread. */
char *cloche_room_meta(const char *link);

const ClocheDoor *cloche_door_new(void);
void cloche_door_free(const ClocheDoor *door);
void cloche_door_cancel(const ClocheDoor *door);

/* Each blocks until the walk ends and returns its end code. */
int32_t cloche_door_enter(const ClocheDoor *door, const char *link, const char *name,
                          void *context, ClocheStepFn on_step, ClocheRoomFn on_room,
                          ClocheFileFn on_file);
int32_t cloche_door_host(const ClocheDoor *door, const char *origin, const char *name,
                         void *context, ClocheStepFn on_step, ClocheRoomFn on_room,
                          ClocheFileFn on_file);
int32_t cloche_door_enter_call(const ClocheDoor *door, const char *link, const char *name,
                               void *context, ClocheStepFn on_step, ClocheRoomFn on_room,
                               ClocheFileFn on_file, const ClocheVideo *video, bool quiet);
int32_t cloche_door_host_call(const ClocheDoor *door, const char *origin, const char *name,
                              void *context, ClocheStepFn on_step, ClocheRoomFn on_room,
                              ClocheFileFn on_file, const ClocheVideo *video, bool quiet);

void cloche_door_beta_pass(const ClocheDoor *door, const char *pass);
/* 0 Let in, 1 Not now, 2 Not today. */
bool cloche_door_answer(const ClocheDoor *door, const char *id, int32_t answer);
bool cloche_door_admit_all(const ClocheDoor *door);
bool cloche_door_change_invites(const ClocheDoor *door, bool renew);
bool cloche_door_ask_verify(const ClocheDoor *door);
bool cloche_door_end_for_all(const ClocheDoor *door);
/* enabled: -1 none, 0 false, 1 true. */
bool cloche_door_direct(const ClocheDoor *door, const char *action, const char *op,
                        const char *target, int32_t enabled);
/* Each "on", "off" or "any". */
bool cloche_door_set_rules(const ClocheDoor *door, const char *camera, const char *mic);
bool cloche_door_note(const ClocheDoor *door, const char *note);
/* A message id, or -1 not in the room, -2 too long, -3 the person is gone. */
int64_t cloche_door_say(const ClocheDoor *door, const char *body);
int64_t cloche_door_say_to(const ClocheDoor *door, const char *to, const char *body);
bool cloche_door_hand(const ClocheDoor *door, bool raised);
bool cloche_door_react(const ClocheDoor *door, const char *emoji);
void cloche_door_devices(const ClocheDoor *door, bool camera, bool mic);
void cloche_door_tone(const ClocheDoor *door, const char *tone);
void cloche_door_set_away(const ClocheDoor *door, bool away);
void cloche_door_hear_room(const ClocheDoor *door, bool on);
void cloche_door_reduce_noise(const ClocheDoor *door, bool on);
/* The call's mic and speaker: platform ids, or on macOS "name:" and the device's
 * name; empty for the system's default. */
void cloche_door_audio_devices(const ClocheDoor *door, const char *mic, const char *speaker);
void cloche_door_peephole_preview(const ClocheDoor *door, bool on);
void cloche_door_peek_image(const ClocheDoor *door, const uint8_t *jpeg, size_t len);
uint64_t cloche_door_frames_opened(const ClocheDoor *door);
/* 0 to 1, or -1 for none. */
double cloche_door_mic_level(const ClocheDoor *door);
/* Lines "<id> <level>". */
char *cloche_door_levels(const ClocheDoor *door);

/* Host: Screen Capture Deterrence and file sharing for the room. */
bool cloche_door_capture_deterrence(const ClocheDoor *door, bool on);
bool cloche_door_set_notes(const ClocheDoor *door, bool on);
void cloche_door_set_captions(const ClocheDoor *door, bool on);
void cloche_door_set_own_captions(const ClocheDoor *door, bool on);
size_t cloche_door_take_audio(const ClocheDoor *door, const char *member, int16_t *out, size_t cap, uint32_t *rate);
bool cloche_door_file_share(const ClocheDoor *door, bool on);
/* `files`: "name US size" rows joined by RS; `to` empty for the room. Ids joined by commas, or null. */
char *cloche_door_file_offer(const ClocheDoor *door, const char *to, const char *files);
bool cloche_door_file_answer(const ClocheDoor *door, const char *fid, bool accept);
bool cloche_door_file_cancel(const ClocheDoor *door, const char *fid);
bool cloche_door_file_push(const ClocheDoor *door, const char *fid, uint64_t at,
                           const uint8_t *bytes, size_t len);
bool cloche_door_file_wrote(const ClocheDoor *door, const char *fid, uint64_t upto);
bool cloche_door_file_fail(const ClocheDoor *door, const char *fid);

/* Null on failure. */
const ClocheVideo *cloche_video_new(bool camera);
void cloche_video_free(const ClocheVideo *video);
/* NV12 (bi-planar 4:2:0) planes of a locked CVPixelBuffer. */
void cloche_video_camera_frame(const ClocheVideo *video, const uint8_t *y, size_t y_len,
                               size_t y_stride, const uint8_t *uv, size_t uv_len,
                               size_t uv_stride, uint32_t width, uint32_t height,
                               int32_t degrees, int64_t timestamp_us);
/* Lines "<id> <frames> <width> <height>". */
char *cloche_video_tiles(const ClocheVideo *video);
/* This member's screen share: frames as NV12 planes, sound as cloche_screen_sound_feed()
 * 16-bit stereo 48 kHz samples. */
bool cloche_door_share_start(const ClocheDoor *door, const ClocheVideo *video, uint32_t width,
                             uint32_t height, bool sound);
void cloche_door_share_stop(const ClocheDoor *door, const ClocheVideo *video);
void cloche_video_screen_frame(const ClocheVideo *video, const uint8_t *y, size_t y_len,
                               size_t y_stride, const uint8_t *uv, size_t uv_len,
                               size_t uv_stride, uint32_t width, uint32_t height,
                               int64_t timestamp_us);
size_t cloche_screen_sound_feed(void);
void cloche_video_screen_sound(const ClocheVideo *video, const int16_t *samples, size_t len);
void cloche_video_show(const ClocheVideo *video, const char *member, bool shown);
/* The newest frame after `seen`, BGRA with rows width * 4 apart: the bytes it
 * needs (0 for none newer), copied into `out` when `cap` is enough. */
size_t cloche_video_frame(const ClocheVideo *video, const char *member, uint64_t seen,
                          uint8_t *out, size_t cap, uint32_t *width, uint32_t *height,
                          int32_t *degrees, uint64_t *seq);
