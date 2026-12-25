// operation_offset.w converts the color a layer draw contributes: 1 encodes
// linear layer pixels into the Perceptual composite, 2 decodes the composite.
// 3 keeps a composite's coverage within 0–1 for a layer's pages, and 4 also
// decodes it. Higher values are twice a `color_tone`, which an odd value
// also encodes.
fn scene_space(c:vec4<f32>)->vec4<f32> {
    return scene_convert(c,settings.operation_offset.w);
}
fn scene_sample(image:texture_2d<f32>,uv:vec2<f32>)->vec4<f32> {
    return working_sample_float(image,uv*vec2<f32>(textureDimensions(image)));
}
// A one-to-one copy has exact half-pixel coordinates. Reconstructing them
// from interpolated UVs introduces a crop-size-dependent bilinear footprint.
fn scene_read(image:texture_2d<f32>,v:Vertex)->vec4<f32> {
    let local=v.position.xy-settings.rect.xy;
    let dimensions=vec2<f32>(textureDimensions(image));
    if all(dimensions==settings.rect.zw) {
        if all(fract(settings.rect.xy)==vec2<f32>(0.)) {
            return textureLoad(image,clamp(vec2<i32>(floor(local)),vec2<i32>(0),vec2<i32>(dimensions)-1),0);
        }
        return working_sample_float(image,local);
    }
    return working_sample_float(image,local*(dimensions/settings.rect.zw));
}
fn scene_image_texel(p:vec2<i32>)->vec4<f32> {
    if any(p<vec2(0)) || any(p>=vec2<i32>(textureDimensions(front))) {return vec4(0.);}
    return textureLoad(front,p,0);
}
fn scene_image_bilinear(world:vec2<f32>)->vec4<f32> {
    let m=settings.operation_linear;
    let local=vec2(m.x*world.x+m.z*world.y,m.y*world.x+m.w*world.y)+settings.operation_offset.xy;
    if any(local<vec2(-.5)) || any(local>vec2<f32>(textureDimensions(front))+vec2(.5)) {return vec4(0.);}
    let p=local-vec2(.5);let base=vec2<i32>(floor(p));let t=fract(p);
    // Almost every footprint is interior. Prove its four loads valid once,
    // keeping transparent-edge handling out of each interior texture fetch.
    if all(base>=vec2(0)) && all(base+vec2(1)<vec2<i32>(textureDimensions(front))) {
        return mix(mix(textureLoad(front,base,0),textureLoad(front,base+vec2(1,0),0),t.x),
            mix(textureLoad(front,base+vec2(0,1),0),textureLoad(front,base+vec2(1,1),0),t.x),t.y);
    }
    return mix(mix(scene_image_texel(base),scene_image_texel(base+vec2(1,0)),t.x),
        mix(scene_image_texel(base+vec2(0,1)),scene_image_texel(base+vec2(1,1)),t.x),t.y);
}
fn scene_image(v:Vertex)->vec4<f32> {
    let world=(v.position.xy-settings.rect.xy)+settings.color.xy;
    let m=settings.operation_linear;
    let count=vec2<u32>(clamp(floor(vec2(length(m.xy),length(m.zw))+.5),vec2(1.),vec2(4.)));
    var sum=vec4(0.);
    for (var j=0u;j<count.y;j++) {
        for (var i=0u;i<count.x;i++) {
            sum+=scene_image_bilinear(world+(vec2(f32(i),f32(j))+.5)/vec2<f32>(count)-.5);
        }
    }
    return sum/f32(count.x*count.y);
}
// Closest point on an ellipse from the Lagrange multiplier equation:
// sum((axis * point / (axis^2 + t))^2) = 1. Bounded bisection avoids
// eccentricity-dependent convergence and keeps outline width in image pixels.
fn ellipse_distance(point: vec2<f32>, axes: vec2<f32>) -> f32 {
    let swap = axes.y > axes.x;
    let r = select(axes, axes.yx, swap);
    let p = abs(select(point, point.yx, swap));
    let inside = dot(p/r,p/r) < 1.;
    if r.x-r.y < r.x*.000001 { return length(p)-r.x; }
    let r2 = r*r;
    var q: vec2<f32>;
    if p.y <= r.y*.000001 {
        let x = min(r.x,r2.x*p.x/(r2.x-r2.y));
        q = vec2<f32>(x,r.y*sqrt(max(0.,1.-x*x/r2.x)));
    } else {
        var low = r.y*p.y-r2.y;
        var high = 0.;
        if !inside { low = max(0.,low); high = length(r*p); }
        for (var i=0u;i<24u;i++) {
            let t = (low+high)*.5;
            let v = r*p/max(r2+t,vec2<f32>(.000000000001));
            if dot(v,v)>1. { low=t; } else { high=t; }
        }
        q = r2*p/max(r2+(low+high)*.5,vec2<f32>(.000000000001));
    }
    return select(length(p-q),-length(p-q),inside);
}
fn figure_coverage(p: vec2<f32>) -> vec2<f32> {
    let code = u32(settings.options.y)%16u;
    let shape = code%3u;
    let paint = code/3u;
    let a = settings.backdrop.xy;
    let b = settings.backdrop.zw;
    let half_width = settings.options.z*.5;
    var d: f32;
    if shape==0u {
        let delta=b-a;
        let t=clamp(dot(p-a,delta)/max(dot(delta,delta),.000001),0.,1.);
        d=length(p-a-delta*t)-half_width;
    } else {
        let radius=abs(b-a)*.5;
        let local=p-(a+b)*.5;
        if shape==1u {
            let q=abs(local)-radius;
            d=length(max(q,vec2<f32>(0.)))+min(max(q.x,q.y),0.);
        } else { d=ellipse_distance(local,radius); }
    }
    if shape==0u { return vec2(clamp(.5-d,0.,min(1.,settings.options.z)),0.); }
    if paint==1u { return vec2(clamp(.5-d,0.,1.),0.); }
    let outer=clamp(.5+half_width-d,0.,1.);
    let inner=clamp(.5-half_width-d,0.,1.);
    return vec2(outer-inner,select(inner,0.,paint==0u));
}
fn figure_color(p: vec2<f32>, guide: vec4<f32>) -> vec4<f32> {
    var coverage=figure_coverage(p);
    for (var copy=1u;copy<symmetry_sections(guide);copy++) {
        coverage=max(coverage,figure_coverage(symmetry_source(guide,copy,p)));
        coverage.y=min(coverage.y,1.-coverage.x);
    }
    let foreground=vec4<f32>(settings.color.rgb*settings.color.a,settings.color.a);
    let background=vec4<f32>(settings.source_over.rgb*settings.source_over.a,settings.source_over.a);
    return foreground*coverage.x+background*coverage.y;
}
fn scene_clip(v:Vertex) {
    if any(v.uv<vec2<f32>(0.)) || any(v.uv>vec2<f32>(1.)) {discard;}
}
fn fill_line_alpha(v:Vertex)->vec4<f32> {
    let pixel=textureLoad(front,vec2<i32>(floor(v.position.xy-settings.rect.xy)),0);
    let seed=textureLoad(front,vec2(0,i32(textureDimensions(front).y)-1),0);
    return vec4(select(pixel.a,0.,all(pixel==seed)));
}
@fragment fn fragment_fill_lines(v:Vertex)->@location(0) vec4<f32> {
    scene_clip(v);
    return fill_line_alpha(v);
}
@fragment fn fragment_main(v:Vertex)->@location(0) vec4<f32> {
    scene_clip(v);
    let op=u32(settings.options.x);
    if op==0u {return settings.color;}
    if op==23u {return fill_line_alpha(v);}
    let raw=scene_read(front,v);
    var dst=vec4(0.);
    if scene_needs_back(op) {dst=scene_read(back,v);}
    if op==1u || op==13u || op==14u || op==17u || op==19u {return scene_pointwise(raw,dst,v);}
    if op==2u {let m=mix(raw.r,1.-raw.r,settings.options.z);return vec4<f32>(m);}
    if op==20u {return working_decode(vec4<f32>(vec3<f32>(raw.r),1.));}
    if op==16u {return raw*settings.options.y+dst*settings.options.z;}
    if op==3u {let coverage=select(dst.a,dst.r,settings.options.y==2.);return raw*mix(coverage,1.-coverage,settings.options.z);}
    let a=(1.-raw.a)*.42;
    return scene_space(vec4<f32>(.46,.12,.8,1.)*a);
}
@fragment fn fragment_coverage(v:Vertex)->@location(0) vec4<f32> {
    scene_clip(v);
    let raw=scene_read(front,v);
    let dst=scene_read(back,v);
    if settings.options.x==22. {return vec4<f32>(raw.r*(1.-dst.r));}
    let gray=clamp(dot(sdr_encode(working_to_srgb(working_unassociate(raw)),0u),vec3<f32>(.2126,.7152,.0722)),0.,1.)*raw.a;
    return vec4<f32>(clamp(gray+dst.r*(1.-raw.a),0.,1.));
}
fn scene_operation_local(v:Vertex)->vec2<f32> {
    return settings.extent.zw+v.uv*settings.rect.zw;
}
fn scene_operation_point(local:vec2<f32>)->vec2<f32> {
    return mat2x2<f32>(settings.operation_linear.xy,settings.operation_linear.zw)*local+settings.operation_offset.xy;
}
fn scene_operation_paper(src:vec4<f32>,local:vec2<f32>)->vec4<f32> {
    if settings.operation_offset.z>0. {
        let paper=paper_sample(scene_paper,paper_sampling,local,settings.source_over,settings.paper_axes);
        let h=clamp(.5+settings.operation_offset.z*(paper-.5),0.,1.);
        let contact=relief_transfer((.25-(.5-h))/.05);
        return src*((1.-exp(-6.*contact))/(1.-exp(-6.)));
    }
    return src;
}
fn scene_operation_over(src:vec4<f32>,dst:vec4<f32>)->vec4<f32> {
    if settings.options.w>.5 {return vec4<f32>(src.rgb*dst.a+dst.rgb*(1.-src.a),dst.a);}
    return src+dst*(1.-src.a);
}
struct FillInput {src:vec4<f32>,dst:vec4<f32>,band:f32}
fn scene_fill_input(v:Vertex)->FillInput {
    scene_clip(v);
    let raw=scene_read(front,v);
    let src=scene_operation_paper(vec4<f32>(settings.color.rgb*settings.color.a,settings.color.a)*raw.r,scene_operation_local(v));
    let dst=scene_read(back,v);
    var band=0.;if settings.options.z>.5 {band=scene_read(scene_extra,v).r;}
    return FillInput(src,dst,band);
}
fn scene_fill_over(input:FillInput)->vec4<f32> {
    if input.band>.5 {return input.dst+input.src*select(1.-input.dst.a,0.,settings.options.w>.5);}
    return scene_operation_over(input.src,input.dst);
}
@fragment fn fragment_fill(v:Vertex)->@location(0) vec4<f32> {
    let input=scene_fill_input(v);
    if settings.operation_linear.z==1. && input.band>0. {return fill_edge_value(scene_operation_local(v),input.dst,input.src,input.band<.5);}
    return scene_fill_over(input);
}
@fragment fn fragment_fill_opaque(v:Vertex)->@location(0) vec4<f32> {
    let input=scene_fill_input(v);
    if settings.operation_linear.z==1. && input.band>0. {return fill_opaque_edge_value(scene_operation_local(v),input.dst,input.src,input.band<.5);}
    return scene_fill_over(input);
}
@fragment fn fragment_gradient(v:Vertex)->@location(0) vec4<f32> {
    scene_clip(v);
    let local=scene_operation_local(v);
    let p=scene_operation_point(local);
    let flags=u32(settings.options.z);
    let t=gradient_shape(p-settings.backdrop.xy,settings.backdrop.zw-settings.backdrop.xy,flags%4u,flags>=4u);
    let sample=gradient_sample(0xffffffffu,t);
    let color=gradient_dither(sample.color,p,settings.options.y,sample.dither);
    let raw=scene_read(front,v);
    let src=scene_operation_paper(vec4(color.rgb*color.a,color.a)*settings.color.x*raw.r,local);
    return scene_operation_over(src,scene_read(back,v));
}
@fragment fn fragment_figure(v:Vertex)->@location(0) vec4<f32> {
    scene_clip(v);
    let src=figure_color(scene_operation_point(scene_operation_local(v)),settings.paper_axes)*scene_read(front,v).r;
    let dst=scene_read(back,v);
    if settings.options.y>=16. {return select(dst*(1.-src.a),dst,settings.options.w>.5);}
    return scene_operation_over(src,dst);
}
@fragment fn fragment_blend(v:Vertex)->@location(0) vec4<f32> {
    scene_clip(v);
    let src=blend_opacity(scene_read(front,v),settings.options.y);
    let dst=scene_read(back,v);
    return blend_layer(src,dst,u32(settings.options.z),settings.options.w>.5);
}
@fragment fn fragment_image(v:Vertex)->@location(0) vec4<f32> {
    return scene_space(scene_image(v))*settings.options.y;
}
@fragment fn fragment_tone(v:Vertex)->@location(0) vec4<f32> {
    scene_clip(v);
    let spread=max(settings.color.zw/settings.rect.zw-1.,vec2<f32>(0.))/3.;
    var ink=vec4<f32>(0.);
    for (var j=-1;j<=1;j++) {
        for (var i=-1;i<=1;i++) {
            let p=settings.color.xy+v.uv*settings.color.zw+vec2<f32>(f32(i),f32(j))*spread;
            ink+=scene_sample(front,p/vec2<f32>(textureDimensions(front)));
        }
    }
    return hdr_map_sdr(ink/9.,settings.operation_linear,settings.operation_offset);
}

fn scene_needs_back(op:u32)->bool {
    return !(op==1u || op==2u || op==20u || op==13u);
}
fn scene_pointwise(raw: vec4<f32>, dst: vec4<f32>, v: Vertex) -> vec4<f32> {
    let op = u32(settings.options.x);
    if op == 17u {
        let original=working_unassociate(raw);
        let low=working_unassociate(working_encode(dst));
        return vec4<f32>((.5+(original-low)*.5)*raw.a,raw.a);
    }
    var color = raw;
    var m = 1.;
    if op == 14u { color = raw + dst * (1. - raw.a); }
    else if op == 19u {
        let size=vec2<f32>(textureDimensions(front));
        let p=(v.position.xy-settings.rect.xy)*size/settings.rect.zw;
        let preview=textureLoad(front,clamp(vec2<i32>(floor(p)),vec2(0),vec2<i32>(size)-1),0);
        let base=dst;
        if settings.options.z>.5 {
            let result=working_encode(preview)+working_encode(base)*(1.-preview.a);
            if settings.operation_offset.w==1. {return result*settings.options.y;}
            color = working_decode(result);
        } else { color = preview+base*(1.-preview.a); }
    } else if op != 1u {
        m = settings.options.z;
    }
    let src = scene_space(color) * m * settings.options.y;
    if settings.options.x == 13. { return scene_convert(src + settings.source_over * (1. - src.a),settings.extent.w); }
    return src;
}
