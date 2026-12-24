fn scene_convert(c:vec4<f32>,convert:f32)->vec4<f32> {
    if convert==1. {return working_encode(c);}
    if convert>4. {
        let shown=color_tone(c,u32(convert)>>1u,WORKING_LUMA);
        if (u32(convert)&1u)!=0u {return working_encode(shown);}
        return shown;
    }
    var r=c;
    if convert==2. || convert==4. {r=working_decode(c);}
    if convert==3. || convert==4. {r=working_clamp(r);}
    return r;
}
