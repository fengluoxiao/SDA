// Shared Windows WASM / Android native decoder preparation. Never duplicate capture patches.
import {execFileSync} from 'node:child_process';
import {readFileSync,writeFileSync,existsSync,mkdirSync,cpSync} from 'node:fs';
import {resolve,join} from 'node:path';
import {fileURLToPath} from 'node:url';
export const root=resolve(fileURLToPath(new URL('..',import.meta.url)));
export function prepareMpegh(build) {
const upstream=resolve(process.env.SDA_MPEGH_SOURCE_DIR??join(root,'vendor/libmpegh')), pin='f7ff0ac78d4d83f0b853bf2dff2ef075c92724f8';
const run=(cmd,args)=>execFileSync(cmd,args,{cwd:root,stdio:'inherit',windowsHide:true});
if(!existsSync(join(upstream,'README.md'))){run('git',['clone','https://github.com/ittiam-systems/libmpegh.git',upstream]);run('git',['-C',upstream,'checkout',pin]);}
const actualRevision=execFileSync('git',['-C',upstream,'rev-parse','HEAD'],{encoding:'utf8'}).trim();
// Verified archive imports may have different commit metadata but must have the identical pinned source tree.
if(actualRevision!==pin && execFileSync('git',['-C',upstream,'rev-parse','HEAD^{tree}'],{encoding:'utf8'}).trim()!=="8af8a0f7fce44c91f4c3d69e7969440543b4c714")throw Error('Unexpected libmpegh source tree');
mkdirSync(build,{recursive:true});
const dec=join(build,'decoder');cpSync(join(upstream,'decoder'),dec,{recursive:true});
// Keep source/OAM/DRC storage consistent with the shared 128-source route.
// Codec profile/level checks and rendered-speaker layouts retain their limits.
for(const [file, patches] of [
 ['ia_core_coder_cnst.h', [['MAX_NUM_CHANNELS','128'],['MAX_NUM_ELEMENTS','128']]],
 ['ia_core_coder_config.h', [['MAX_ELEMENTS_USAC','(128)'],['MAX_CHANNEL_COUNT','(128)'],['MAX_NUM_OAM_OBJS','(128)']]],
 ['impeghd_oam_dec_defines.h', [['MAX_NUM_OAM_OBJS','(128)']]],
 ['impeghd_ele_interaction_intrfc.h', [['MAE_MAX_NUM_OBJECTS','(128)']]],
 ['impd_drc_common.h', [['MAX_CHANNEL_COUNT','(128)']]],
]) {
 const path=join(dec,file);let text=readFileSync(path,'utf8');
 for(const [name,value] of patches) {
  const pattern=new RegExp('(^[ \t]*#define[ \t]+'+name+'[ \t]+)[^\r\n]+','gm');
  if(!pattern.test(text))throw Error('MPEG-H source capacity anchor changed: '+name);
  text=text.replace(pattern, '$1'+value);
 }
 writeFileSync(path,text);
}
const types=join(dec,'impeghd_type_def.h');
// Use the host libc types on wasm32 and native 64-bit targets. Decoder maths is unchanged.
writeFileSync(types,readFileSync(types,'utf8')
  .replace(/^typedef .*\b(?:size_t|ptrdiff_t|intptr_t);.*$/gm,'')
  .replace('#define IMPEGHD_TYPE_DEF_H','#define IMPEGHD_TYPE_DEF_H\n#include <stddef.h>\n#include <stdint.h>'));

// The upstream MHAS parser reserves the entire ~1 MiB DRC payload on every
// call, including packets without loudness metadata. Only str_loud_info is used.
// Keep the exact same parser/member type, but not its unrelated config/gain data:
// iOS dispatch workers can have a 544 KiB stack (confirmed in a device crash).
let mhas=readFileSync(join(dec,'impeghd_mhas_parse.c'),'utf8').replaceAll('\r\n','\n');
const drcLocal='      ia_drc_payload_struct str_drc_payload;';
const drcMember='&str_drc_payload.str_loud_info,';
if(mhas.split(drcLocal).length!==2 || mhas.split(drcMember).length!==2)throw Error('MHAS stack patch anchor changed');
mhas=mhas.replace(drcLocal,'      ia_drc_loudness_info_set_struct str_loud_info;')
  .replace(drcMember,'&str_loud_info,');
// Preserve a bounded source programme-loudness snapshot for native playback.
// The existing parser remains authoritative; PCM/OAM/decoder DRC are unchanged.
mhas='void sda_capture_programme_loudness(float);\n'+mhas;
const loudnessCall='      err_code = impd_drc_mpegh3da_parse_loudness_info_set(&str_loud_info,\n                                                           pstr_bit_buf);';
if(mhas.split(loudnessCall).length!==2)throw Error('MHAS programme loudness anchor changed');
mhas=mhas.replace(loudnessCall,'      WORD32 sda_loudness_start_bits=pstr_bit_buf->cnt_bits;\n'+loudnessCall+`
      if (!err_code) {
        WORD32 used=sda_loudness_start_bits-pstr_bit_buf->cnt_bits;
        if(used<0 || used>(pkt_len<<3))return IA_MPEGH_DEC_EXE_NONFATAL_INSUFFICIENT_METADATA_BYTES;
        ia_core_coder_skip_bits_buf(pstr_bit_buf,(pkt_len<<3)-used);
      }
      if (!err_code) for (int i=0;i<str_loud_info.loudness_info_count && i<LOUDNESS_INFO_COUNT_MAX;i++) {
        ia_drc_loudness_info_struct *entry=&str_loud_info.loudness_info[i];
        if(entry->loudness_info_type!=0 || entry->drc_set_id!=0 || entry->downmix_id!=0)continue;
        for(int j=0;j<entry->measurement_count && j<MEASUREMENT_COUNT_MAX;j++) {
          ia_drc_loudness_measure_struct *measurement=&entry->loudness_measure[j];
          if(measurement->method_def==1) {sda_capture_programme_loudness(measurement->method_value);break;}
        }
      }`);
writeFileSync(join(dec,'impeghd_mhas_parse.c'),mhas);

let source=readFileSync(join(upstream,'decoder/ia_core_coder_decode_main.c'),'utf8').replaceAll('\r\n','\n');
source=source.replace('#include <math.h>',`/* SDA capture hooks added 2026-09-14; original license retained. */
void sda_capture_reference(int,int,float **);
void sda_capture_pcm(int,int,int,int,int,int,float (*)[1024]);
void sda_capture_bed(int,int);
void sda_capture_object(int,int,float,float,float,float,float,float,float,float,int,int);
#include <math.h>`);
const pcmAnchor='  if (mpegh_dec_handle->p_config->extrn_rend_flag && ia_signals_3da->num_ch > 0)';
if(!source.includes(pcmAnchor))throw Error('PCM hook anchor changed');
const capture=`  { int cicp=0;
    for(int g=0;g<ia_signals_3da->num_sig_group;g++) if(ia_signals_3da->group_type[g]==0) {cicp=ia_signals_3da->audio_ch_layout[g].cicp_spk_layout_idx;break;}
    sda_capture_pcm(pstr_dec_data->str_usac_data.ccfl,
      ia_signals_3da->num_ch+ia_signals_3da->num_audio_obj+ia_signals_3da->num_hoa_transport_ch,
      ia_signals_3da->num_ch,ia_signals_3da->num_audio_obj,ia_signals_3da->num_hoa_transport_ch,cicp,
      pstr_dec_data->str_usac_data.time_sample_vector);
    int ch=0,group=0;
    for(int g=0;g<ia_signals_3da->num_sig_group;g++) if(ia_signals_3da->group_type[g]==0){
      ia_speaker_config_3d *cfg=ia_signals_3da->differs_from_ref_layout[g]?&ia_signals_3da->audio_ch_layout[group]:&pstr_asc->ref_spk_layout;
      group++;
      for(int c=0;c<ia_signals_3da->num_sig[g];c++){
        int idx=-1,type=cfg->spk_layout_type;
        int layout=cfg->cicp_spk_layout_idx;
        if(type==0 && layout>0 && layout<=20 && layout!=8 && c<impgehd_cicp_get_num_ls[layout])idx=ia_cicp_idx_ls_set_map_tbl[layout][c];
        if(type==1)idx=cfg->cicp_spk_idx[c];
        if(type==2 && cfg->str_flex_spk.str_flex_spk_descr[c].is_cicp_spk_idx)idx=cfg->str_flex_spk.str_flex_spk_descr[c].cicp_spk_idx;
        sda_capture_bed(ch++,idx);
      }
    }
  }
`;
// ASI group member IDs index decoded signals, never an output-layout CICP index.
source=source.replace('pstr_dec_data->str_frame_data.str_audio_specific_config.channel_configuration,',
  'ia_signals_3da->num_ch + ia_signals_3da->num_audio_obj + ia_signals_3da->num_hoa_transport_ch,');
// Capture after default group selection/gain processing, before object rendering.
const afterMdp='  for (ele = 0; ele < num_elements; ele++)\n  {\n    if ((ID_EXT_ELE_UNI_DRC';
if(!source.includes(afterMdp))throw Error('MDP hook anchor changed');
source=source.replace(afterMdp,capture+afterMdp);
const objAnchor='        if (mpegh_dec_handle->p_config->extrn_rend_flag)';
if(!source.includes(objAnchor))throw Error('Object hook anchor changed');
source=source.replace(objAnchor,`        { ia_oam_dec_state_struct *md=&pstr_dec_data->str_obj_ren_dec_state.str_obj_md_dec_state;
          int duration=pstr_usac_config->obj_md_cfg.frame_length;
          int total=pstr_usac_config->obj_md_cfg.cc_frame_length/duration, current=0;
          for(int f=0;f<total;f++) {
            if(total==1)current=1;
            else if(md->sub_frame_obj_md_present[f]){current++;if(current>total)current%=total;}
            else if(f==0)current=total;
            for(int ob=0;ob<md->num_objects;ob++) {int i=(current-1)*md->num_objects+ob;
              sda_capture_object(ob,f*duration,md->azimuth_descaled[i],md->elevation_descaled[i],
                md->radius_descaled[i],md->gain_descaled[i],md->spread_width_descaled[i],
                md->spread_height_descaled[i],md->spread_depth_descaled[i],
                pstr_dec_data->str_enh_obj_md_frame.diffuseness[ob],
                pstr_usac_config->obj_md_cfg.is_screen_rel_obj[ob],duration);
            }}
        }
${objAnchor}`);
// Read-only programme measurement before the upstream output limiter. Preserve
// its actual PCM24 output and compatibility-bed signal byte for byte.
const referenceAnchor='  if (peak_lim_flag)\n  {\n    impegh_dec_peak_limiter';
if(source.split(referenceAnchor).length!==2)throw Error('MPEG-H reference hook anchor changed');
source=source.replace(referenceAnchor,`  if (!ptr_config->resample_output)
    sda_capture_reference(frame_length,*ptr_num_out_chnl,ptr_audio_buff);
${referenceAnchor}`);
writeFileSync(join(build,'ia_core_coder_decode_main.c'),source);
const cmake=readFileSync(join(upstream,'CMakeLists.txt'),'utf8');
const sources=[...cmake.slice(cmake.indexOf('add_library'),cmake.indexOf(')',cmake.indexOf('add_library'))).matchAll(/decoder\/[\w]+\.c/g)].map(m=>m[0].endsWith('/ia_core_coder_decode_main.c')?join(build,'ia_core_coder_decode_main.c'):join(build,m[0]));
return {pin,includes:dec,sources:[...sources,join(root,'packages/core/mpegh/bridge.c')]};
}
if(process.argv[1] && resolve(process.argv[1])===fileURLToPath(import.meta.url)) {
  const build=resolve(process.argv[2]);
  const manifest=prepareMpegh(build);
  writeFileSync(join(build,'sources.json'),JSON.stringify(manifest));
}
