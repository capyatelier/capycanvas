fn square_pixels(q:vec2<f32>,edge:f32)->vec2<f32> {
    let boundary=floor(q)+.5;
    return boundary+clamp((q-boundary)*edge,vec2(-.5),vec2(.5));
}
fn border_tap(image:texture_2d<f32>,extent:vec2<f32>,outside:f32,p:vec2<i32>)->vec4<f32> {
    if any(p<vec2(0)) || any(p>=vec2<i32>(textureDimensions(image))) {return vec4(outside);}
    let covered=clamp(extent-vec2<f32>(p),vec2(0.),vec2(1.));
    return mix(vec4(outside),textureLoad(image,p,0),covered.x*covered.y);
}
fn border_sample(image:texture_2d<f32>,linear_sampler:sampler,extent:vec2<f32>,outside:f32,q:vec2<f32>)->vec4<f32> {
    let size=vec2<f32>(textureDimensions(image));
    if any(q<=vec2(-.5)) || any(q>=size+.5) {return vec4(outside);}
    if all(q>=vec2(.5)) && all(q<=floor(extent)-.5) {
        return sample_float(image,linear_sampler,q/size,0.);
    }
    let s=clamp(q-.5,vec2(-2.),size+1.);
    let base=vec2<i32>(floor(s));
    let f=fract(s);
    return mix(mix(border_tap(image,extent,outside,base),border_tap(image,extent,outside,base+vec2(1,0)),f.x),
        mix(border_tap(image,extent,outside,base+vec2(0,1)),border_tap(image,extent,outside,base+vec2(1,1)),f.x),f.y);
}
fn mip_sample(image:texture_2d<f32>,linear_sampler:sampler,extent:vec2<f32>,outside:f32,point:vec2<f32>,lod:u32,origin:vec2<f32>)->vec4<f32> {
    let scale=exp2(f32(lod));let q=point/scale;let edge=extent/scale;
    if any(q<vec2(0.)) || any(q>=edge) {return vec4(outside);}
    let size=vec2<f32>(textureDimensions(image,lod));
    let last=ceil(edge)-1.;let fraction=edge-last;let previous=last-.5;
    let adjusted=select(q,previous+(q-previous)/((fraction+1.)*.5),q>previous);
    return sample_float(image,linear_sampler,(clamp(adjusted,vec2(.5),last+.5)-origin/scale)/size,f32(lod));
}
fn pyramid_sample(image:texture_2d<f32>,linear_sampler:sampler,extent:vec2<f32>,outside:f32,q:vec2<f32>,lod:f32,max_lod:f32,origin:vec2<f32>)->vec4<f32> {
    let level=clamp(lod,0.,max_lod);let low=u32(floor(level));let weight=fract(level);
    if any(q<vec2(0.)) || any(q>=extent) {return vec4(outside);}
    let side=exp2(ceil(level));
    if all(q<=(floor(extent/side)-.5)*side) {
        return sample_float(image,linear_sampler,(q-origin)/vec2<f32>(textureDimensions(image)),level);
    }
    var a=vec4(0.);var b=vec4(0.);
    for (var i=0u;i<select(2u,1u,weight<0.00001);i++) {b=mip_sample(image,linear_sampler,extent,outside,q,low+i,origin);if i==0u {a=b;}}
    if weight<0.00001 {return a;}
    return mix(a,b,weight);
}
fn area_sample(image:texture_2d<f32>,linear_sampler:sampler,extent:vec2<f32>,outside:f32,
    center:vec2<f32>,dx:vec2<f32>,dy:vec2<f32>)->vec4<f32> {
    let a=center-dx-dy;let b=center+dx-dy;let c=center-dx+dy;let d=center+dx+dy;
    let low=min(min(a,b),min(c,d));let high=max(max(a,b),max(c,d));
    var sum:vec4<f32>;
    if all(low>=vec2(.5)) && all(high<=floor(extent)-.5) {
        let size=vec2<f32>(textureDimensions(image));
        sum=sample_float(image,linear_sampler,a/size,0.)
            +sample_float(image,linear_sampler,b/size,0.)
            +sample_float(image,linear_sampler,c/size,0.)
            +sample_float(image,linear_sampler,d/size,0.);
    } else {
        sum=border_sample(image,linear_sampler,extent,outside,a)+border_sample(image,linear_sampler,extent,outside,b)+border_sample(image,linear_sampler,extent,outside,c)+border_sample(image,linear_sampler,extent,outside,d);
    }
    return sum*.25;
}
