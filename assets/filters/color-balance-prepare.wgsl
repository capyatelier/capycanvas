fn capy_prepare_color_balance(local:vec3<u32>,global:vec3<u32>) {
    let shadows=vec3(prep_parameter(0u,0u).x,prep_parameter(1u,0u).x,prep_parameter(2u,0u).x);
    let midtones=vec3(prep_parameter(3u,0u).x,prep_parameter(4u,0u).x,prep_parameter(5u,0u).x);
    let highlights=vec3(prep_parameter(6u,0u).x,prep_parameter(7u,0u).x,prep_parameter(8u,0u).x);
    let black=(max(shadows.r,max(shadows.g,shadows.b))-shadows)/255.;
    let white=1.+(min(highlights.r,min(highlights.g,highlights.b))-highlights)/255.;
    let center=select(0.,(max(midtones.r,max(midtones.g,midtones.b))+min(midtones.r,min(midtones.g,midtones.b)))*.5,prep_parameter(9u,0u).x>.5);
    let adjusted=any(shadows!=vec3(0.)) || any(midtones!=vec3(0.)) || any(highlights!=vec3(0.));
    prep_store(0u,vec4(black,select(0.,1.,adjusted)));
    prep_store(1u,vec4(1./max(white-black,vec3(1./255.)),0.));
    prep_store(2u,vec4(exp2((center-midtones)/100.),0.));
}
