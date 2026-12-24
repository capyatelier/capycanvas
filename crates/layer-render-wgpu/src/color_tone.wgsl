fn color_tone(value:vec4<f32>,tone:u32,luma:vec3<f32>)->vec4<f32> {
    let kind=tone>>20u;
    if kind==0u {return value;}
    let gray=dot(value.rgb,luma);
    if kind==1u {return vec4(vec3(gray),value.a);}
    let encoded=f32((tone>>10u)&1023u)/1000.;
    let threshold=select(pow((encoded+.055)/1.055,2.4),encoded/12.92,encoded<=.04045);
    let white=gray*1.00001>=threshold*value.a;
    let shown=value.a>0. && value.a>=f32(tone&1023u)/1000. && kind!=select(4u,3u,white);
    return select(vec4(0.),vec4(vec3(f32(white)),1.),shown);
}
