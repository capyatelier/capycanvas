fn hdr_sdr_pq_encode(nits:f32)->f32 {
    let p=pow(nits/10000.,2610./16384.);
    return pow((3424./4096.+2413./128.*p)/(1.+2392./128.*p),2523./32.);
}
fn hdr_sdr_pq_decode(code:f32)->f32 {
    let p=pow(code,32./2523.);
    return 10000.*pow(max(p-3424./4096.,0.)/(2413./128.-2392./128.*p),16384./2610.);
}
