/* SDA MPEG-H bridge, 2026. Upstream decoder is unmodified outside the build hooks.
 * One instance per dedicated worker. No rendered speaker channels are labelled as objects. */
#include <stdlib.h>
#include <string.h>
#include <stdint.h>
#include "impeghd_api.h"
#include "impeghd_memory_standards.h"
#define LIMIT 128
#define SAMPLES 4096
typedef struct {
  ia_input_config in;
  ia_output_config out;
  float pcm[LIMIT * SAMPLES], metadata[LIMIT * 16 * 12];
  int frames, channels, objects, beds, hoa, layout, rows, created, capture_error;
  float reference_pcm[2*SAMPLES];
  int reference_frames, reference_channels;
  float programme_loudness_lufs;
  int programme_loudness_present;
  int bed_indices[LIMIT];
} sda_state;
static sda_state default_state;
static sda_state *sda_active = &default_state;
/* Native callers serialize selecting/using a context. WASM keeps its existing
 * single-worker ABI and default state. No upstream decoder globals are shared. */
void *sda_context_create(void) { return calloc(1, sizeof(sda_state)); }
void sda_context_select(void *p) { sda_active = p ? (sda_state *)p : &default_state; }
void sda_context_destroy(void *p) { if (sda_active == p) sda_active = &default_state; free(p); }
void sda_capture_bed(int ch,int cicp){if(ch>=0&&ch<LIMIT)sda_active->bed_indices[ch]=cicp;else sda_active->capture_error=3;}
int sda_bed(int ch){return ch>=0&&ch<LIMIT?sda_active->bed_indices[ch]:-1;}
static void *alloc_mem(UWORD32 n, UWORD32 a) { return calloc(1, n + a); }
void sda_capture_pcm(int n, int ch, int bed, int obj, int ho, int cicp, float src[][1024]) {
  sda_active->frames=n; sda_active->channels=ch; sda_active->beds=bed; sda_active->objects=obj; sda_active->hoa=ho; sda_active->layout=cicp; sda_active->rows=0;sda_active->capture_error=0;
  for(int c=0;c<LIMIT;c++)sda_active->bed_indices[c]=-1;
  if(n<=0 || n>1024 || ch<=0 || ch>LIMIT || bed<0 || obj<0 || ho<0 || bed+obj+ho!=ch) {sda_active->frames=0;sda_active->capture_error=1;return;}
  for(int c=0;c<ch;c++) for(int s=0;s<n;s++) sda_active->pcm[c*n+s]=src[c][s]/32768.0f;
}
/* Meter-only stereo master, before the upstream peak limiter. That limiter
 * changes the reference's loudness without touching SDA's captured sources. */
void sda_capture_reference(int n,int ch,float **src) {
  sda_active->reference_frames=sda_active->reference_channels=0;
  if(n<=0||n>SAMPLES||ch!=2)return;
  for(int s=0;s<n;s++)for(int c=0;c<2;c++)sda_active->reference_pcm[s*2+c]=src[c][s]/32768.0f;
  sda_active->reference_frames=n;sda_active->reference_channels=2;
}
void sda_capture_programme_loudness(float lufs) {
  if(lufs>=-70.0f && lufs<=10.0f) {
    sda_active->programme_loudness_lufs=lufs;
    sda_active->programme_loudness_present=1;
  }
}
int sda_has_programme_loudness(void){return sda_active->programme_loudness_present;}
float sda_programme_loudness(void){return sda_active->programme_loudness_lufs;}
void sda_capture_object(int id,int offset,float az,float el,float radius,float gain,
                        float w,float h,float d,float diffuse,int screen,int duration) {
  if(sda_active->rows>=LIMIT*16){sda_active->capture_error=2;return;}
  if(id<0 || id>=sda_active->objects || offset<0 || offset>=sda_active->frames){sda_active->capture_error=3;return;}
  float *p=sda_active->metadata+12*sda_active->rows++;
  p[0]=id;p[1]=offset;p[2]=az;p[3]=el;p[4]=radius;p[5]=gain;
  p[6]=w;p[7]=h;p[8]=d;p[9]=diffuse;p[10]=screen;p[11]=duration;
}
void sda_close(void) {if(sda_active->created)ia_mpegh_dec_delete(&sda_active->out);sda_active->created=0;memset(&sda_active->in,0,sizeof(sda_active->in));memset(&sda_active->out,0,sizeof(sda_active->out));sda_active->frames=sda_active->rows=sda_active->capture_error=sda_active->reference_frames=sda_active->reference_channels=sda_active->programme_loudness_present=0;sda_active->programme_loudness_lufs=0;}
int sda_open_layout(int raw, int requested_layout) {
  sda_close();sda_active->in.ui_mhas_flag=1;sda_active->in.ui_raw_flag=raw;sda_active->in.ui_pcm_wd_sz=24;
  sda_active->in.ui_cicp_layout_idx=requested_layout;sda_active->in.i_preset_id=-1;
  sda_active->out.malloc_mpegh=alloc_mem;sda_active->out.free_mpegh=free;
  int err=ia_mpegh_dec_create(&sda_active->in,&sda_active->out);sda_active->created=1;return err;
}
int sda_open(int raw) { return sda_open_layout(raw, 2); }
void *sda_input(void){return sda_active->out.mem_info_table[2].mem_ptr;}
int sda_capacity(void){return sda_active->out.ui_inp_buf_size;}
int sda_decode(int n){
  sda_active->frames=sda_active->rows=sda_active->capture_error=sda_active->reference_frames=sda_active->reference_channels=0;sda_active->in.num_inp_bytes=n;sda_active->out.num_out_bytes=0;sda_active->out.i_bytes_consumed=0;
  int err=sda_active->out.ui_init_done?ia_mpegh_dec_execute(sda_active->out.pv_ia_process_api_obj,&sda_active->in,&sda_active->out):ia_mpegh_dec_init(sda_active->out.pv_ia_process_api_obj,&sda_active->in,&sda_active->out);
  if(err||!sda_active->out.num_out_bytes)sda_active->frames=sda_active->rows=0;
  return err;
}
int sda_info(int key){switch(key){case 0:return sda_active->out.i_bytes_consumed;case 1:return sda_active->out.ui_init_done;case 2:return sda_active->out.i_samp_freq;case 3:return sda_active->frames;case 4:return sda_active->channels;case 5:return sda_active->objects;case 6:return sda_active->beds;case 7:return sda_active->hoa;case 8:return sda_active->layout;case 9:return sda_active->rows;case 10:return sda_active->out.num_out_bytes;case 11:return sda_active->out.i_num_chan;case 12:return sda_active->capture_error;case 13:return sda_active->reference_frames;case 14:return sda_active->reference_channels;default:return 0;}}
void *sda_pcm(void){return sda_active->pcm;}
void *sda_metadata(void){return sda_active->metadata;}
void *sda_rendered(void){return sda_active->out.mem_info_table[3].mem_ptr;}

void *sda_reference(void){return sda_active->reference_pcm;}
