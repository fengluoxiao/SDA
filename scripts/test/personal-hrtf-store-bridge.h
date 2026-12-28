#ifndef SDA_PERSONAL_HRTF_STORE_TEST_BRIDGE_H
#define SDA_PERSONAL_HRTF_STORE_TEST_BRIDGE_H

char *sda_ios_validate_hrtf(const char *path);
char *sda_ios_prepare_hrtf_diffuse_field(const char *path);
void sda_ios_string_free(char *string);

#endif
