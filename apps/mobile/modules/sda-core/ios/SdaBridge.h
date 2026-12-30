#ifndef SDA_BRIDGE_H
#define SDA_BRIDGE_H
#include "PersonalHrtfNative/SdaHrtfSolver.h"
#include "PersonalHrtfNative/SdaHrtfMesh.h"
#include "PersonalHrtfNative/SdaHrtfProject.h"
#include <stddef.h>
#include <stdint.h>
#include <stdbool.h>
char *sda_ios_validate_hrtf(const char *path);
char *sda_ios_prepare_hrtf_diffuse_field(const char *path);
void *sda_ios_create(const char *config, const char *hrtf, char **error);
char *sda_ios_output_device_profile(const char *route);
uint64_t sda_headphone_create(const char *root);
void sda_headphone_destroy(uint64_t service);
char *sda_headphone_command(uint64_t service, const char *operation, const char *args);
void sda_headphone_string_free(char *text);
void *sda_ios_prepare_cues(const char *path, const char *layout, float gain, bool diffuseFieldTuning, bool perSourceDiffuseField, char **error);
void *sda_ios_prepare_reference(const char *path, const char *layout, const char *id, float gain, bool diffuseFieldTuning, bool perSourceDiffuseField, char **error);
char *sda_ios_apply_cues(void *engine, void *prepared);
void sda_ios_free_cues(void *prepared);
char *sda_ios_command(void *engine, const char *op, const char *args);
char *sda_ios_feed(void *engine, const uint8_t *bytes, size_t length);
void sda_ios_render(void *engine, float *left, float *right, size_t frames);
void sda_ios_close(void *engine);
void sda_ios_acceleration_foreground(bool active);
char *sda_ios_sdar_metadata(const char *path);
int32_t sda_ios_is_sdar(const char *path);
void sda_ios_string_free(char *string);
// Fresh complete stereo reference. Serialized feeder calls; never an audio callback.
void *sda_ios_stereo_reference_create(const char *path, bool alac, char **error);
void *sda_ios_mpegh_reference_create(const char *path, bool speakers, char **error);
char *sda_ios_mpegh_reference_step(void *reference);
void sda_ios_mpegh_reference_close(void *reference);
void *sda_ios_av3a_reference_create(const char *path, char **error);
void *sda_ios_av3a_reference_create_with_hrtf(const char *path, const char *hrtf, char **error);
char *sda_ios_stereo_reference_step(void *reference);
void sda_ios_stereo_reference_close(void *reference);
// Apple-decoded 48 kHz interleaved Float32 ALAC stereo, bounded control calls.
char *sda_ios_alac_feed(void *engine, const uint8_t *pcm, size_t length, bool upmix);
void *sda_ios_alac_speakers_create(bool upmix);
// Live ALAC reads require capacity_frames * 12 floats; query stride after read.
void sda_ios_alac_speakers_upmix(void *decoder, bool enabled);
size_t sda_ios_speakers_channels(void *decoder);
char *sda_ios_alac_speakers_feed(void *decoder, const uint8_t *pcm, size_t length, bool finish);
// Control/PCM calls must be serialized by the host; no realtime callback uses this handle.
void *sda_ios_speakers_create(char **error);
void *sda_ios_av3a_speakers_create(char **error);
char *sda_ios_speakers_feed(void *decoder, const uint8_t *bytes, size_t length, bool finish);
size_t sda_ios_speakers_read(void *decoder, float *pcm, size_t capacity_frames);
char *sda_ios_speakers_objects(void *decoder, uint64_t consumed_frames);
void sda_ios_speakers_apple_loudness(void *handle, bool enabled);
void sda_ios_speakers_balance(void *decoder, bool enabled);
char *sda_ios_speakers_load_programme_loudness(void *decoder, const char *path, const char *codec);
char *sda_ios_speakers_set_programme_loudness(void *decoder, double lufs);
void sda_ios_speakers_measure_only(void *decoder);
char *sda_ios_speakers_measurement(void *decoder);
char *sda_ios_speakers_measured(void *decoder, const char *measurement);
void sda_ios_speakers_close(void *decoder);
// Experimental bounded source frames + OAM. Serialized non-realtime calls only.
void *sda_ios_sources_create(char **error);
char *sda_ios_sources_feed(void *decoder, const uint8_t *bytes, size_t length, bool finish);
char *sda_ios_sources_next(void *decoder);
void sda_ios_sources_close(void *decoder);
char *sda_ios_extract_mpegh_mp4(const char *source, const char *output);
char *sda_ios_mp4_programme_loudness(const char *path, const char *codec);
#endif
