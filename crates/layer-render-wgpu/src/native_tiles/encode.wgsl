struct Settings { maximum:u32, scale:u32, curve:u32, flags:u32, region:vec4<u32> }
struct ChangedCells {side:u32,enabled:u32,padding0:u32,padding1:u32,cells:array<atomic<u32>>}
var<private> original:vec4<f32>;
fn comparison_enabled()->bool {return (settings.flags&2u)!=0u;}
TEXTURES
@group(0) @binding(TRANSFER_BINDING) var<storage,read> transfer:array<vec2<f32>>;
@group(0) @binding(SETTINGS_BINDING) var<uniform> settings:Settings;
fn load_working(tile:u32,pixel:vec2<i32>)->vec4<f32> {
    switch tile { LOADS default: { return vec4(0.); } }
}
fn store_outputs(tile:u32,pixel:vec2<u32>,result:vec4<u32>,linear:vec4<f32>) {
    mark_canonical(tile,pixel,linear);
    switch tile { STORES default: { return; } }
}
fn store_result(tile:u32,pixel:vec2<u32>, result:vec4<u32>) {
    store_outputs(tile,pixel,result,native_associated(native_color(result,settings.maximum,settings.scale),(settings.flags&1u)!=0u));
}
fn quantize(value:f32)->u32 {
    return quantize_sdr(value,settings.maximum,settings.scale,settings.curve);
}
@compute @workgroup_size(8,8)
fn main(@builtin(global_invocation_id) invocation:vec3<u32>) {
    if any(invocation.xy>=settings.region.zw) {return;}
    let pixel=invocation.xy+settings.region.xy;
    original=load_working(invocation.z,vec2<i32>(pixel));
    var value=publishable(original);
    FLOAT_PUBLICATION
    let alpha=quantize_coverage(value.a,settings.maximum);
    if alpha==0u {store_result(invocation.z,pixel,vec4(0u));return;}
    var rgb=value.rgb;
    let limit=select(1.,value.a,(settings.flags&1u)!=0u);
    // Clamp only at the declared native SDR publication boundary. Clamp before
    // division so finite extended RGB cannot overflow while unassociating.
    rgb=clamp(rgb,vec3(0.),vec3(limit));
    if (settings.flags&1u)!=0u {rgb/=value.a;}
    let result=vec4(quantize(rgb.r),quantize(rgb.g),quantize(rgb.b),alpha);
    store_result(invocation.z,pixel,result);
}
