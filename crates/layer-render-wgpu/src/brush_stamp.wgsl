struct Params { bounds: vec4<f32>, count: u32, shape_only: u32, strength: f32, width: u32, height: u32, first: u32, column: u32, columns: u32 }
struct Entry { dab: u32, weight: f32 }
@group(0) @binding(0) var<uniform> style: Style;
@group(0) @binding(1) var<storage,read> contacts: array<Dab>;
@group(0) @binding(2) var<uniform> params: Params;
@group(0) @binding(3) var<storage,read_write> output: array<u32>;
@group(0) @binding(4) var<storage,read> extents: array<vec4<f32>>;
@group(0) @binding(5) var<storage,read> entries: array<Entry>;

@compute @workgroup_size(16,4)
fn stamp(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x>=params.columns || id.y>=params.height {return;}
    let column=params.column+id.x;
    let end=params.first+params.count;
    var packed=0u;
    for(var sample=0u;sample<4u;sample++) {
        let pixel=vec2<u32>(column*4u+sample,id.y);
        var world=mix(params.bounds.xy,params.bounds.zw,(vec2<f32>(pixel)+0.5)/vec2<f32>(f32(params.width),f32(params.height)));
        if CONTACT_HARD {world=floor(world)+0.5;}
        let field=contact_field(world);
        var alpha=0.0;
        for(var k=params.first;k<end;k++) {
            let entry=entries[k];
            let extent=extents[entry.dab];
            if any(world<extent.xy) || any(world>extent.zw) {continue;}
            let dab=contacts[entry.dab];
            let coverage=brush_footprint(dab,world,field);
            let next=select(brush_alpha(dab,coverage),coverage*params.strength,params.shape_only!=0u)*entry.weight;
            if contact_uniform() {alpha=max(alpha,next);}
            else {alpha+=(1.0-alpha)*next;}
        }
        packed|=u32(round(clamp(alpha*style.canvas_opacity.z,0.0,1.0)*255.0))<<(sample*8u);
    }
    output[id.y*(params.width/4u)+column]=packed;
}
