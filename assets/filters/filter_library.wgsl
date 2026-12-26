// Original WGSL filter library. Parameters, footprints and pass order are in
// manifest.json. No platform code or filter-specific renderer branches.
const FX_PI:f32=3.141592653589793;
fn fx_period(value:f32)->f32 {return max(value,1./256.);}
fn fx_axis(degrees:f32)->vec2<f32> {
    let wrapped=fma(-floor(degrees/360.+.5),360.,degrees);
    let quadrant=i32(floor(wrapped/90.+.5));
    let angle=fma(-f32(quadrant),90.,wrapped)*(FX_PI/180.);let z=angle*angle;
    let sine=angle*fma(z,fma(z,fma(z,fma(z,fma(z,-2.5052107943679403e-8,2.7557318844628753e-6),-.00019841270113829523),.008333333767950535),-.1666666716337204),1.);
    let cosine=fma(z,fma(z,fma(z,fma(z,fma(z,fma(z,2.0876755879584152e-9,-2.755731998149713e-7),2.4801587642286904e-5),-.0013888889225199819),.0416666679084301),-.5),1.);
    switch (quadrant&3) {case 1:{return vec2<f32>(-sine,cosine);}case 2:{return vec2<f32>(-cosine,-sine);}case 3:{return vec2<f32>(sine,-cosine);}default:{return vec2<f32>(cosine,sine);}}
}
fn fx_rotate(p:vec2<f32>,axis:vec2<f32>)->vec2<f32> {return vec2<f32>(p.x*axis.x-p.y*axis.y,p.x*axis.y+p.y*axis.x);}
fn fx_straight(c:vec4<f32>)->vec3<f32> {return fx_unassociate(c);}
fn fx_cell(p:vec2<f32>,seed:u32)->u32 {
    let q=vec2<u32>(vec2<i32>(floor(p)));return q.x*1664525u+q.y*1013904223u+seed*747796405u;
}
fn fx_hash(cell:u32)->f32 {let h=(cell^(cell>>15u))*2246822519u;return f32(h^(h>>13u))/4294967295.;}
fn fx_random(p:vec2<f32>,seed:u32)->f32 {return fx_hash(fx_cell(p,seed));}
fn fx_noise(p:vec2<f32>,seed:u32)->f32 {
    let f=fract(p);let t=f*f*(3.-2.*f);let h=fx_cell(p,seed);
    return mix(mix(fx_hash(h),fx_hash(h+1664525u),t.x),mix(fx_hash(h+1013904223u),fx_hash(h+1015568748u),t.x),t.y)*2.-1.;
}
fn fx_hash2(cell:u32)->vec2<f32> {let h=(cell^(cell>>15u))*2246822519u;let v=h^(h>>13u);return vec2<f32>(vec2<u32>(v>>16u,v&65535u))/65535.;}
fn fx_noise2(p:vec2<f32>,seed:u32)->vec2<f32> {
    let f=fract(p);let t=f*f*(3.-2.*f);let h=fx_cell(p,seed);
    return mix(mix(fx_hash2(h),fx_hash2(h+1664525u),t.x),mix(fx_hash2(h+1013904223u),fx_hash2(h+1015568748u),t.x),t.y)*2.-1.;
}
fn fx_fbm(p:vec2<f32>,octaves:u32,seed:u32)->vec2<f32> {
    var q=p;var total=vec2<f32>(0.);var weight=.5;var norm=0.;
    for(var i=0u;i<octaves;i+=1u){total+=fx_noise2(q,seed+i)*weight;norm+=weight;q=fx_rotate(q,vec2<f32>(.8,.6))*2.07+7.3;weight*=.5;}
    return total/max(norm,.00001);
}
fn fx_bright(c:vec4<f32>,threshold:f32)->vec4<f32> {
    if threshold<0. {return c;}
    let l=fx_luma(fx_straight(c));return c*max(l-threshold,0.)/max(l,.00001);
}
fn fx_erf(x:f32)->f32 {
    let a=abs(x);let t=1./(1.+.3275911*a);
    let polynomial=(((((1.061405429*t-1.453152027)*t)+1.421413741)*t-.284496736)*t+.254829592)*t;
    return sign(x)*(1.-polynomial*exp(-a*a));
}
fn fx_wide_blur(p:vec2<f32>,axis:vec2<f32>,threshold:f32,info:vec4<f32>)->vec4<f32> {
    let radius=i32(info.y);let sigma=info.z;let side=info.w;
    let bounds=fx_sample_bounds();let coordinate=dot(p,axis);
    let first=max(-radius,i32(ceil((dot(bounds.xy,axis)-coordinate)/side)));
    let last=min(radius,i32(floor((dot(bounds.zw,axis)-coordinate)/side)));
    if first>last {return fx_bright(fx_sample(p),threshold);}
    let spread=sigma*1.41421356237;let tail=fx_erf((f32(radius)+.5)/spread);
    let norm=1./(sigma*2.50662827463*tail);
    let left=(tail+fx_erf((f32(first)-.5)/spread))/(2.*tail);
    let right=(tail-fx_erf((f32(last)+.5)/spread))/(2.*tail);
    var sum=fx_bright(fx_sample(p+axis*f32(first-1)*side),threshold)*(max(left,0.)*.5);
    sum+=fx_bright(fx_sample(p+axis*f32(last+1)*side),threshold)*(max(right,0.)*.5);
    for(var i=first;i<=last;i+=2) {
        let x=f32(i)/sigma;let y=f32(i+1)/sigma;
        let a=exp(-.5*x*x);let b=select(0.,exp(-.5*y*y),i<last);let pair=a+b;
        let offset=(f32(i)+b/pair)*side;
        sum+=fx_bright(fx_sample(p+axis*offset),threshold)*(pair*norm*.5);
    }
    let result=ldexp(clamp(sum,vec4(-1.7014117e38),vec4(1.7014117e38)),vec4<i32>(1));
    return vec4(result.rgb,clamp(result.a,0.,1.));
}
fn fx_blur(p:vec2<f32>,base:u32,axis:vec2<f32>,threshold:f32)->vec4<f32> {
    let info=fx_lookup(base,0u,0u);
    if info.z>0. {return fx_wide_blur(p,axis,threshold,info);}
    let center=fx_bright(fx_sample(p),threshold);
    if info.y==0. {return center;}
    var sum=center*(info.x*.5);
    for(var i=1u;i<=u32(info.y);i+=1u){let tap=fx_lookup(base,0u,i);let offset=axis*tap.x;
        let pair=working_sample_mix(fx_bright(fx_sample(p-offset),threshold),fx_bright(fx_sample(p+offset),threshold),.5);
        sum+=pair*tap.y;
    }
    let result=ldexp(clamp(sum,vec4(-1.7014117e38),vec4(1.7014117e38)),vec4<i32>(1));
    return vec4(result.rgb,clamp(result.a,0.,1.));
}
fn capy_blur_h(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{return fx_blur(p,b,vec2<f32>(1.,0.),-1.);}
fn capy_gaussian_blur(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{return fx_blur(p,b,vec2<f32>(0.,1.),-1.);}
fn capy_unsharp_mask(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let original=fx_original(p);let blurred=capy_gaussian_blur(c,p,b);let detail=fx_straight(original)-fx_straight(blurred);
    let threshold=fx_parameter(b,2u).x/100.;let gate=smoothstep(threshold,threshold+.02,length(detail));
    var rgb=fx_straight(original)+detail*(fx_parameter(b,1u).x/100.)*gate;
    if !FX_HDR {rgb=clamp(rgb,vec3<f32>(0.),vec3<f32>(1.));}
    return vec4<f32>(rgb*original.a,original.a);
}
fn capy_high_pass(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let original=fx_original(p);let blurred=capy_gaussian_blur(c,p,b);
    return fx_rgba(.5+(fx_rgb(original)-fx_rgb(blurred))*fx_parameter(b,1u).x/100.,original.a);
}
fn capy_bloom_h(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{return fx_blur(p,b,vec2<f32>(1.,0.),fx_parameter(b,2u).x/100.);}
fn capy_bloom(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let original=fx_original(p);let glow=capy_gaussian_blur(c,p,b)*fx_parameter(b,1u).x/100.;
    let alpha=min(1.,original.a+glow.a);var rgb=original.rgb+glow.rgb;
    if !FX_HDR {rgb=min(rgb,vec3<f32>(alpha));}
    return vec4<f32>(rgb,alpha);
}
fn capy_soft_focus(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let original=fx_original(p);let soft=fx_straight(capy_gaussian_blur(c,p,b))*original.a;
    return vec4<f32>(mix(original.rgb,max(original.rgb,soft),fx_parameter(b,1u).x/100.),original.a);
}
fn capy_pencil(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let original=fx_original(p);let blur=capy_gaussian_blur(c,p,b);
    let ratio=clamp((fx_luma(fx_rgb(original))+.01)/(fx_luma(fx_rgb(blur))+.01),0.,1.);
    let ink=1.-pow(ratio,1.+fx_parameter(b,1u).x*.12);
    return fx_rgba(mix(fx_parameter(b,3u).rgb,fx_parameter(b,2u).rgb,ink),original.a);
}
fn capy_motion_blur(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let distance=fx_parameter(b,0u).x;if distance<.001{return c;}
    let axis=fx_axis(fx_parameter(b,1u).x);let count=max(2u,u32(ceil(distance))+1u);var sum=vec4<f32>(0.);
    var block=vec4<f32>(0.);let weight=.5/f32(count);
    for(var i=0u;i<count;i+=1u){
        block+=fx_sample(p+axis*distance*(f32(i)/f32(count-1u)-.5))*weight;
        if (i&255u)==255u {sum+=block;block=vec4<f32>(0.);}
    }
    sum+=block;
    let result=ldexp(clamp(sum,vec4(-1.7014117e38),vec4(1.7014117e38)),vec4<i32>(1));
    return vec4(result.rgb,clamp(result.a,0.,1.));
}
fn capy_denoise(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let amount=fx_parameter(b,0u).x/100.;if amount<.0001{return c;}
    let radius=2;let center=fx_straight(c);let range=.01+amount*.35;
    var sum=vec3<f32>(0.);var total=0.;
    for(var y=-radius;y<=radius;y+=1){for(var x=-radius;x<=radius;x+=1){
        let v=fx_sample(p+vec2<f32>(f32(x),f32(y)));let diff=fx_straight(v)-center;
        let weight=exp2(-dot(diff,diff)/(range*range))/(1.+f32(x*x+y*y))*v.a;
        sum+=fx_straight(v)*weight;total+=weight;
    }}return vec4<f32>(sum/max(total,.000001)*c.a,c.a);
}
fn capy_edge_detect(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let radius=fx_parameter(b,0u).x;var dx=0.;var dy=0.;
    for(var y=-1;y<=1;y+=1){for(var x=-1;x<=1;x+=1){
        let l=fx_luma(fx_straight(fx_sample(p+vec2<f32>(f32(x),f32(y))*radius)));
        dx+=l*f32(x)*select(1.,2.,y==0);dy+=l*f32(y)*select(1.,2.,x==0);
    }}var edge=clamp(length(vec2<f32>(dx,dy))*.25*fx_parameter(b,1u).x/100.,0.,1.);
    if fx_parameter(b,2u).x>.5{edge=1.-edge;}return fx_rgba(vec3<f32>(edge),c.a);
}
fn capy_white_balance(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let t=fx_parameter(b,0u).x/100.;let tint=fx_parameter(b,1u).x/100.;let original=fx_straight(c);
    var rgb=original*exp2(vec3<f32>(t*.8+tint*.25,-tint*.5,-t*.8+tint*.25));
    if fx_parameter(b,2u).x>.5 {
        let l=fx_luma(rgb);
        if FX_EXTENDED {if l!=0. {rgb*=fx_luma(original)/l;}}
        else {rgb*=fx_luma(original)/max(l,.000001);}
    }
    return vec4<f32>(fx_output_range(rgb)*c.a,c.a);
}
fn capy_split_tone(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let rgb=fx_rgb(c);let l=fx_luma(rgb);let balance=fx_parameter(b,2u).x/250.;
    let tone=mix(fx_parameter(b,0u).rgb,fx_parameter(b,1u).rgb,smoothstep(.15+balance,.85+balance,l));
    return fx_rgba(mix(rgb,fx_preserve_luma(tone,l),fx_parameter(b,3u).x/100.),c.a);
}
fn capy_vignette(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let center=vec2<f32>(fx_parameter(b,3u).x,fx_parameter(b,4u).x)/100.;
    let d=length((p/fx_extent()-center)*2.);let radius=fx_parameter(b,1u).x/100.;let soft=max(.01,fx_parameter(b,2u).x/100.);
    let mask=smoothstep(radius*(1.-soft),radius,d);var rgb=c.rgb*exp2(-2.*mask*fx_parameter(b,0u).x/100.);
    if !FX_HDR {rgb=min(rgb,vec3<f32>(c.a));}
    return vec4<f32>(rgb,c.a);
}
fn capy_film_grain(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let size=fx_period(fx_parameter(b,1u).x);let frame=u32(floor(fx_time(b)*24.));
    var grain=vec3<f32>(fx_random(p/size,frame));if fx_parameter(b,2u).x>.5{grain=vec3<f32>(grain.x,fx_random(p/size,frame+13u),fx_random(p/size,frame+37u));}
    let rgb=fx_rgb(c);let l=fx_luma(rgb);let amplitude=(.15+.85*sqrt(max(0.,l*(1.-l))*4.))*fx_parameter(b,0u).x/250.*min(1.,max(size,1.)/fx_footprint());
    return fx_rgba(rgb+(grain-.5)*amplitude,c.a);
}
fn capy_halftone(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let size=fx_period(fx_parameter(b,0u).x);let axis=fx_axis(fx_parameter(b,1u).x);let q=fx_rotate(p,axis)/size;
    let center=fx_rotate((floor(q)+.5)*size,vec2<f32>(axis.x,-axis.y));let l=fx_luma(fx_rgb(fx_sample(center)));
    let density=clamp((1.-l-.5)*(1.+fx_parameter(b,2u).x/100.)+.5,0.,1.);let radius=.7071068*sqrt(density);
    let dot=1.-smoothstep(radius-.5/size,radius+.5/size,length(fract(q)-.5));
    let ink=select(select(dot,1.,density>=.9999),0.,density<=.0001);
    return fx_rgba(mix(fx_parameter(b,4u).rgb,fx_parameter(b,3u).rgb,ink),c.a);
}
fn screentone_dot_cdf(s:f32)->f32 {
    let r2=max(select(2.*s,2.*(1.-s),s>=.5),0.);
    let r=sqrt(r2);
    let c=clamp(.70710678/max(r,1e-6),-1.,1.);
    let full=FX_PI*r2;
    let seg=4.*(r2*acos(c)-.70710678*sqrt(max(r2-.5,0.)));
    let half_area=select(full-seg,full,r2<=.5)*.25;
    return select(1.-half_area,half_area,s>=.5);
}
fn screentone_step(x:f32,t:f32,k:f32)->f32 {
    if x<=0. {return 0.;}
    if x>=1. {return 1.;}
    let w=min(k,2.*min(x,1.-x));
    if w<=1e-6 {return select(0.,1.,t<x);}
    return smoothstep(-.5,.5,(x-t)/w);
}
fn screentone_threshold(shape:u32,p:vec2<f32>,size:f32,angle:f32,fp:f32)->f32 {
    let axis=fx_axis(angle);
    if shape==0u {
        var u:f32;
        var v:f32;
        if size<=256. {
            var m=i32(round(size*axis.x));
            var n=i32(round(size*axis.y));
            var cell=m*m+n*n;
            if cell<2 {m=1;n=1;cell=2;}
            let q=select(p-.5,floor(p),fp<=1.001);
            let qi=vec2<i32>(floor(q));
            let qf=q-vec2<f32>(qi);
            let x=((qi.x%cell)+cell)%cell;
            let y=((qi.y%cell)+cell)%cell;
            let u0=(((x*m+y*n)%cell)+cell)%cell;
            let v0=(((y*m-x*n)%cell)+cell)%cell;
            let inv=1./f32(cell);
            let mf=f32(m);
            let nf=f32(n);
            u=fract((f32(u0)+(qf.x-.35)*mf+(qf.y-.20)*nf)*inv);
            v=fract((f32(v0)+(qf.y-.20)*mf-(qf.x-.35)*nf)*inv);
        } else {
            let q=vec2<f32>(p.x*axis.x+p.y*axis.y,p.y*axis.x-p.x*axis.y)/size;
            u=fract(q.x);
            v=fract(q.y);
        }
        let cu=abs(2.*u-1.);
        let cv=abs(2.*v-1.);
        let spot=select(((1.-cu)*(1.-cu)+(1.-cv)*(1.-cv))*.5,1.-(cu*cu+cv*cv)*.5,cu+cv<=1.);
        return screentone_dot_cdf(spot);
    }
    if shape==1u {
        let across=(-axis.y*p.x+axis.x*p.y+.25)/size;
        return abs(2.*fract(across)-1.);
    }
    let grain=max(size*.25,1.);
    let r=fx_rotate(p,axis)/grain;
    let base=floor(r);
    var best_d=1e9;
    var best_h=0u;
    for(var dy=-1;dy<=1;dy+=1){for(var dx=-1;dx<=1;dx+=1){
        let cell=base+vec2<f32>(f32(dx),f32(dy));
        let j=cell+.1+.8*fx_hash2(fx_cell(cell,11u));
        let d=dot(r-j,r-j);
        if d<best_d {best_d=d;best_h=fx_cell(cell,73u);}
    }}
    return fx_hash(best_h);
}
fn capy_screentone(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let shape=u32(fx_parameter(b,0u).x+.5);
    let size=fx_period(fx_parameter(b,1u).x);
    let angle=fx_parameter(b,2u).x;
    let dens=clamp(fx_parameter(b,3u).x/100.,0.,1.);
    let ink_col=fx_parameter(b,4u).rgb;
    let paper_col=fx_parameter(b,5u).rgb;
    let clear_paper=fx_parameter(b,6u).x>.5;
    let fp=fx_footprint();
    let fade=select(0.,1.-smoothstep(1.5,3.,size/fp),fp>1.001);
    let a=clamp(c.a,0.,1.)*dens;
    if a<=0. {return vec4<f32>(0.);}
    let d=1.-clamp(fx_luma(fx_rgb(c)),0.,1.);
    let ad=a*d;
    let ink_px=fx_rgba(ink_col,1.);
    let paper_px=fx_rgba(paper_col,1.);
    let avg=ink_px*ad+paper_px*select(a-ad,0.,clear_paper);
    if fade>=1. {return avg;}
    if fp<=1.001 {
        let t=screentone_threshold(shape,p,size,angle,fp);
        let ink_on=ad>0.&&(ad>=1.||t<ad);
        let paper_on=!clear_paper&&!ink_on&&(a>=1.||t<a);
        return select(select(vec4<f32>(0.),paper_px,paper_on),ink_px,ink_on);
    }
    if shape==2u {
        var ink=0.;
        var cov=0.;
        let step=fp*.25;
        for(var sy=-1;sy<=1;sy+=2){for(var sx=-1;sx<=1;sx+=2){
            let t=screentone_threshold(2u,p+vec2<f32>(f32(sx),f32(sy))*step,size,angle,fp);
            ink+=select(0.,1.,ad>0.&&(ad>=1.||t<ad));
            cov+=select(0.,1.,a>=1.||t<a);
        }}
        let soft=ink_px*(ink*.25)+paper_px*select((cov-ink)*.25,0.,clear_paper);
        return mix(soft,avg,fade);
    }
    let t=screentone_threshold(shape,p,size,angle,fp);
    let k=4.*fp/size;
    let ink=screentone_step(ad,t,k);
    let cov=screentone_step(a,t,k);
    let soft=ink_px*ink+paper_px*select(cov-ink,0.,clear_paper);
    return mix(soft,avg,fade);
}
fn capy_crosshatch(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let spacing=fx_period(fx_parameter(b,0u).x);let width=fx_parameter(b,1u).x;let l=fx_luma(fx_rgb(c));var ink=0.;
    for(var i=0u;i<4u;i+=1u){let axis=fx_axis(fx_parameter(b,2u).x+f32(i)*45.);let distance=abs(fract(dot(p,axis)/spacing)-.5)*spacing;
        let darkness=1.-smoothstep(.7-f32(i)*.18,.9-f32(i)*.18,l);ink=max(ink,(1.-smoothstep(max(0.,width*.5-.5),width*.5+.5,distance))*darkness);}
    return fx_rgba(mix(fx_parameter(b,4u).rgb,fx_parameter(b,3u).rgb,ink),c.a);
}
fn capy_emboss(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let offset=fx_axis(fx_parameter(b,1u).x)*fx_parameter(b,0u).x;
    let slope=fx_luma(fx_rgb(fx_sample(p+offset)))-fx_luma(fx_rgb(fx_sample(p-offset)));
    return fx_rgba(vec3<f32>(.5+slope*fx_parameter(b,2u).x/100.),c.a);
}
fn capy_pixel_mosaic(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{let size=fx_period(fx_parameter(b,0u).x);return fx_sample((floor(p/size)+.5)*size);}
fn capy_chromatic_aberration(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let offset=fx_axis(fx_parameter(b,1u).x)*fx_parameter(b,0u).x;let red=fx_sample(p+offset);let blue=fx_sample(p-offset);
    return vec4<f32>(red.r,c.g,blue.b,max(c.a,max(red.a,blue.a)));
}
fn capy_painterly(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let radius=fx_parameter(b,0u).x;
    let variance_floor:f32=0.000001;
    var least=1e30;var result=vec3<f32>(0.);var weight_sum=0.;
    for(var quadrant=0u;quadrant<4u;quadrant+=1u){
        let sign=vec2<f32>(select(-1.,1.,(quadrant&1u)!=0u),select(-1.,1.,(quadrant&2u)!=0u));
        var sum=vec3<f32>(0.);var total=0.;var center=vec3<f32>(0.);var moment=vec3<f32>(0.);
        for(var y=0u;y<3u;y+=1u){for(var x=0u;x<3u;x+=1u){
            let v=fx_sample(p+sign*vec2<f32>(f32(x),f32(y))*.5*radius);
            sum+=v.rgb;
            let next=total+v.a;
            if v.a>0. && next>0. {
                let value=fx_straight(v);let delta=value-center;
                let gain=v.a/next;moment+=(delta*(total*gain))*delta;center+=delta*gain;
            }
            total=next;
        }}
        if total>.0001 {
            let variance=dot(max(moment/total,vec3<f32>(0.)),vec3<f32>(1.));
            if variance<least {
                let ratio=(variance+variance_floor)/(least+variance_floor);
                let square=ratio*ratio;let scale=square*square;
                result*=scale;weight_sum*=scale;least=variance;
            }
            let ratio=(least+variance_floor)/(variance+variance_floor);
            let square=ratio*ratio;let weight=square*square;
            result+=(sum/total)*weight;weight_sum+=weight;
        }
    }
    if weight_sum>0. {result/=weight_sum;} else {result=fx_straight(c);}
    return vec4<f32>(mix(c.rgb,result*c.a,fx_parameter(b,1u).x/100.),c.a);
}
fn capy_solarize(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{let rgb=fx_rgb(c);return fx_rgba(mix(rgb,select(rgb,1.-rgb,rgb>vec3<f32>(fx_parameter(b,0u).x/100.)),fx_parameter(b,1u).x/100.),c.a);}
fn capy_kaleidoscope(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let center=fx_extent()*vec2<f32>(fx_parameter(b,2u).x,fx_parameter(b,3u).x)/100.;let delta=p-center;
    if all(delta==vec2<f32>(0.)){return fx_sample(center);}
    let rotation=fx_parameter(b,1u).x*FX_PI/180.;let sector=2.*FX_PI/fx_parameter(b,0u).x;
    let index=floor((atan2(delta.y,delta.x)-rotation)/sector+.5);let frame=rotation+index*sector;
    let reduced=frame-floor((frame+FX_PI)/(2.*FX_PI))*(2.*FX_PI);
    let local=fx_rotate(delta,vec2<f32>(cos(reduced),-sin(reduced)));
    return fx_sample(center+fx_rotate(vec2<f32>(local.x,abs(local.y)),vec2<f32>(cos(rotation),sin(rotation))));
}
fn capy_swirl(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let center=fx_extent()*vec2<f32>(fx_parameter(b,2u).x,fx_parameter(b,3u).x)/100.;let delta=p-center;
    let radius=min(fx_extent().x,fx_extent().y)*.5*fx_parameter(b,1u).x/100.;let fade=max(0.,1.-length(delta)/max(radius,.001));
    return fx_sample(center+fx_rotate(delta,fx_axis(fx_parameter(b,0u).x*fade*fade)));
}
fn capy_ripple(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let center=fx_extent()*vec2<f32>(fx_parameter(b,3u).x,fx_parameter(b,4u).x)/100.;let delta=p-center;let radius=length(delta);
    // Reduce each term before subtracting: long-running time must not erase
    // the spatial phase. Keep sin inside WGSL's specified accuracy interval.
    let phase=fract(radius/fx_period(fx_parameter(b,1u).x))-fract(fx_time(b));
    let wave=sin(2.*FX_PI*(phase-floor(phase+.5)));
    return fx_sample(p+delta/max(radius,1.)*wave*fx_parameter(b,0u).x);
}
fn capy_glass(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let q=p/fx_period(fx_parameter(b,1u).x);let rough=fx_parameter(b,2u).x/100.;
    let coarse=vec2<f32>(fx_noise(q,3u),fx_noise(q,17u));let fine=vec2<f32>(fx_noise(q*4.,7u),fx_noise(q*4.,29u));
    return fx_sample(p+mix(coarse,fine,rough)*fx_parameter(b,0u).x);
}
fn capy_rainy_glass(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let scale=fx_period(fx_parameter(b,1u).x);let time=fx_time(b);let grid=p/vec2<f32>(scale,scale*1.5);
    let cell=floor(grid);let seed=fx_random(cell,17u);let phase=fract(time*.35+seed);
    let center=vec2<f32>(.25+.5*fx_random(cell,31u),phase);let delta=fract(grid)-center;
    let enabled=1.-step(fx_parameter(b,2u).x/100.,seed);
    let drop=(1.-smoothstep(.12,.27,length(delta*vec2<f32>(1.,1.3))))*sin(FX_PI*phase)*enabled;
    let trail=(1.-smoothstep(.015,.07,abs(delta.x)))*smoothstep(0.,.4,-delta.y)*.35*enabled;
    let offset=sin(delta*2.*FX_PI)*fx_parameter(b,0u).x*max(drop,trail);
    let source=fx_sample(p+offset);let highlight=drop*(1.-drop)*.08;
    var rgb=source.rgb+highlight*source.a;
    if !FX_HDR {rgb=min(rgb,vec3<f32>(source.a));}
    return vec4<f32>(rgb,source.a);
}
fn capy_vhs(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let time=fx_time(b);let frame=u32(floor(time*24.));let distance=fx_parameter(b,0u).x;
    let jitter=(fx_random(vec2<f32>(floor(p.y/7.),0.),frame)*2.-1.)*distance;
    let q=p+vec2<f32>(jitter,0.);let red=fx_sample(q+vec2<f32>(distance*.3,0.));let green=fx_sample(q);let blue=fx_sample(q-vec2<f32>(distance*.3,0.));
    let alpha=max(red.a,max(green.a,blue.a));var rgb=vec3<f32>(red.r,green.g,blue.b);
    let footprint=fx_footprint();rgb*=1.-fx_parameter(b,2u).x/100.*(.5+.5*sin(p.y*FX_PI)*max(0.,2.-footprint));
    rgb+=(fx_random(p,frame+91u)-.5)*fx_parameter(b,1u).x/(300.*footprint)*alpha;
    if !FX_HDR {rgb=clamp(rgb,vec3<f32>(0.),vec3<f32>(alpha));}
    return vec4<f32>(rgb,alpha);
}
fn capy_crt(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let uv=p/fx_extent()*2.-1.;let q=(uv*(1.+dot(uv,uv)*fx_parameter(b,0u).x/100.)+1.)*.5*fx_extent();
    if any(q<vec2<f32>(0.)) || any(q>fx_extent()){return vec4<f32>(0.);}
    let separation=fx_parameter(b,3u).x;let red=fx_sample(q+vec2<f32>(separation,0.));let green=fx_sample(q);let blue=fx_sample(q-vec2<f32>(separation,0.));
    let alpha=max(red.a,max(green.a,blue.a));var rgb=vec3<f32>(red.r,green.g,blue.b);
    let fade=min(fx_footprint()-1.,1.);let mask=fx_parameter(b,2u).x/100.;let stripe=u32(floor(p.x))%3u;
    let phosphor=mix(select(vec3<f32>(1.-mask),vec3<f32>(1.),vec3<u32>(0u,1u,2u)==vec3<u32>(stripe)),vec3<f32>(1.-mask*2./3.),fade);
    rgb*=phosphor*(1.-fx_parameter(b,1u).x/100.*(.5+.5*cos(p.y*FX_PI)*(1.-fade)));
    rgb*=.98+.02*sin(p.y/fx_extent().y*2.*FX_PI-fx_time(b)*1.4);
    return vec4<f32>(rgb,alpha);
}
fn capy_heat_haze(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let q=p/fx_period(fx_parameter(b,1u).x)+vec2<f32>(0.,-fx_time(b));let detail=fx_parameter(b,3u).x/100.;
    let wave=fx_noise2(q,13u);let noise=mix(wave.x,fx_noise(q*3.7,47u),detail*.5);
    let amount=fx_parameter(b,0u).x*smoothstep(0.,1.,p.y/fx_extent().y);
    return fx_sample(p+vec2<f32>(noise,wave.y*.35)*amount);
}
fn capy_iridescence(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let rgb=fx_rgb(c);let l=fx_luma(rgb);let thickness=l*2.+fx_noise(p/fx_period(fx_parameter(b,1u).x),7u)*.35+fx_time(b);
    let film=.5+.5*cos(thickness*vec3<f32>(5.1,6.4,7.2)+vec3<f32>(0.,1.,2.));
    return fx_rgba(mix(rgb,fx_preserve_luma(film,l),fx_parameter(b,0u).x/100.),c.a);
}
fn capy_domain_warp(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let time=fx_time(b);let q=p/fx_period(fx_parameter(b,1u).x)+vec2<f32>(time*.17,-time*.23);
    return fx_sample(p+fx_fbm(q+fx_fbm(q,2u,3u)*1.4,2u,71u)*fx_parameter(b,0u).x);
}
fn capy_gradient_fill(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
    let extent=fx_extent();let delta=p-extent*vec2(fx_parameter(b,68u).x,fx_parameter(b,69u).x)/100.;
    let shape=u32(fx_parameter(b,65u).x);let scale=fx_parameter(b,67u).x/100.;
    let axis=fx_axis(-fx_parameter(b,66u).x);
    let axis_length=select((abs(axis.x)*extent.x+abs(axis.y)*extent.y)*scale,.5*length(extent)*scale,shape==1u);
    let relative=select(delta,delta+axis*axis_length*.5,shape==0u);
    let t=gradient_shape(relative,axis*axis_length,shape,false);
    let mapped=fx_gradient(b,t,p);
    return vec4(mapped.rgb*mapped.a,mapped.a);
}
