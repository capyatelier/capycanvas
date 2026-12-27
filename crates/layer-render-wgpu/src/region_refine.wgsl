// SPDX-License-Identifier: MIT OR Apache-2.0
// One bit per pixel. Horizontal shifts and vertical reductions process 32
// pixels at once. Parent storage is reused only outside component labeling.
@group(0) @binding(5) var<storage, read_write> region_mask: array<u32>;

fn mask_stride() -> u32 { return (params.extent_seed.x + 31u) / 32u; }
fn mask_word_id(id: vec3<u32>, groups: vec3<u32>) -> u32 {
    return id.x + id.y * groups.x * 64u;
}
fn mask_word(word:u32)->u32 {
    if params.input.x!=0u && params.input.x!=3u {return atomicLoad(&coverage.values[attempt()*mask_stride()*params.extent_seed.y+word]);}
    return region_mask[word];
}
fn mask_bit(p: vec2<i32>) -> bool {
    if any(p < vec2<i32>(0)) || any(p >= vec2<i32>(params.extent_seed.xy)) { return false; }
    return (mask_word(u32(p.y)*mask_stride()+u32(p.x)/32u) & (1u << (u32(p.x)%32u))) != 0u;
}
fn open_word(p:vec2<i32>)->u32 {
    if any(p<vec2<i32>(0)) || p.x>=i32(mask_stride()) || p.y>=i32(params.extent_seed.y) {return 0u;}
    var bits=mask_word(u32(p.y)*mask_stride()+u32(p.x));let tail=params.extent_seed.x%32u;
    if p.x+1==i32(mask_stride()) && tail!=0u {bits&=(1u<<tail)-1u;}
    return bits;
}
fn eroded_row(p:vec2<i32>)->u32 {
    let center=open_word(p);
    return center&((center<<1u)|(open_word(p-vec2(1,0))>>31u))&((center>>1u)|(open_word(p+vec2(1,0))<<31u));
}
fn window_word(id: vec3<u32>, groups: vec3<u32>) -> vec2<u32> {
    let word = mask_word_id(id, groups);
    let stride = (size().x + 31u) / 32u;
    return vec2<u32>((word % stride) * 32u, word / stride);
}
@compute @workgroup_size(64)
fn mark_exterior(@builtin(global_invocation_id) id: vec3<u32>, @builtin(num_workgroups) groups: vec3<u32>) {
    let p = window_word(id, groups);
    let extent = params.extent_seed.xy;
    if p.y >= size().y { return; }
    let q=origin()+p;let word=vec2<i32>(i32(q.x/32u),i32(q.y));
    let wide_bits=eroded_row(word-vec2(0,1))&eroded_row(word)&eroded_row(word+vec2(0,1));
    var marked=NONE;var previous=NONE;var label=NONE;
    for (var i = 0u; i < 32u && p.x+i < size().x; i++) {
        let local = p + vec2<u32>(i, 0u);
        let q = origin() + local;
        let parent=atomicLoad(&parents[local_index(local,size())]);
        if parent!=previous {previous=parent;label=root(parent);}
        if label==NONE {continue;}
        if (wide_bits&(1u<<i))!=0u && label!=marked {set_bit(wide_marks(),label);marked=label;}
        if any(q==vec2<u32>(0)) || any(q+vec2<u32>(1)==extent)
            || (params.input.z!=0u && brush_selection_at(vec2<f32>(q)+.5)<1.) {set_bit(marks(),label);}
    }
}
fn wide_component(label:u32,global:u32)->bool {
    if label==NONE {return false;}
    if label<perimeter(size()){
        return global!=NONE && bit_set(wide_flags(),global-slots());
    }
    return bit_set(wide_marks(),label);
}
fn selected_component(label:u32,global:u32,wide:bool)->bool {
    if label==NONE{return false;}
    if params.input.y!=0u {return true;}
    if !wide && (params.input.z!=0u || (atomicLoad(&parents[seed()+6u])&0x80000000u)!=0u){return false;}
    let border=label<perimeter(size());
    if params.input.z!=0u {
        if border{return !bit_set(flags(),global-slots());}
        return !bit_set(marks(),label);
    }
    let reached=atomicLoad(&parents[seed()+3u])!=0u;
    if border {return reached && global==atomicLoad(&parents[seed()+2u]);}
    return !reached && atomicLoad(&parents[seed()])==window_index() && atomicLoad(&parents[seed()+1u])==label;
}
@compute @workgroup_size(64)
fn component_mask(@builtin(global_invocation_id) id: vec3<u32>, @builtin(num_workgroups) groups: vec3<u32>) {
    let p = window_word(id, groups);
    if p.y >= size().y { return; }
    if params.input.x==4u {let q=origin()+p;region_mask[q.y*mask_stride()+q.x/32u]=0u;return;}
    var packed = 0u;var thin=0u;var previous=NONE;var selected=false;var is_thin=false;
    for (var i = 0u; i < 32u && p.x+i < size().x; i++) {
        let local=p+vec2<u32>(i,0u);let parent=atomicLoad(&parents[local_index(local,size())]);
        if parent!=previous {
            previous=parent;let label=root(parent);var global=NONE;
            if label!=NONE && label<perimeter(size()) {global=root(slots()+slot_base(window_index())+label);}
            let wide=wide_component(label,global);selected=selected_component(label,global,wide);is_thin=label!=NONE && !wide && !selected;
        }
        if selected{packed|=1u<<i;}
        if is_thin{thin|=1u<<i;}
    }
    let q = origin() + p;
    let word=q.y*mask_stride()+q.x/32u;
    region_mask[word]=packed;
    let words=mask_stride()*params.extent_seed.y;
    if thin!=0u && (params.input.x==0u || params.input.z==0u || params.input.w+1u==attempt_count()) {
        atomicOr(&coverage.values[select(0u,attempt_count(),params.input.x!=0u && params.input.z==0u)*words+word],thin);
    }
    if params.input.z!=0u {atomicOr(&coverage.values[select(1u,attempt_count(),params.input.x!=0u)*words+word],packed);}
}
fn refined_coverage(p: vec2<i32>) -> f32 {
    let center = mask_bit(p);
    if params.options.w <= 0. { return select(0., 1., center); }
    // Four corner samples reconstructed from 2x2 neighborhoods. Straight edges
    // stay sharp; diagonal stair corners get quarter coverage. Keep at least
    // one sample for thin selected features, and one hole sample for thin gaps.
    var samples = 0u;
    for (var y = -1; y <= 1; y += 2) {
        for (var x = -1; x <= 1; x += 2) {
            let last = vec2<i32>(params.extent_seed.xy)-1;
            let n = u32(center) + u32(mask_bit(clamp(p+vec2<i32>(x,0), vec2<i32>(0), last)))
                + u32(mask_bit(clamp(p+vec2<i32>(0,y), vec2<i32>(0), last)))
                + u32(mask_bit(clamp(p+vec2<i32>(x,y), vec2<i32>(0), last)));
            samples += u32(n > 2u || (n == 2u && center));
        }
    }
    samples = select(min(samples, 3u), max(samples, 1u), center);
    return f32(samples)*.25;
}

@compute @workgroup_size(64)
fn area_tokens(@builtin(global_invocation_id) id:vec3<u32>,@builtin(num_workgroups) groups:vec3<u32>) {
    let p=window_word(id,groups);if p.y>=size().y {return;}
    let output_size=vec2(bitcast<u32>(params.options.x),bitcast<u32>(params.options.y));
    let output_origin=params.extent_seed.zw;var thin=0u;
    for(var i=0u;i<32u && p.x+i<size().x;i++) {
        let local=p+vec2(i,0u);let q=origin()+local;
        let label=root(local_index(local,size()));var global=NONE;var token=0u;
        if label!=NONE {
            if label<perimeter(size()) {global=root(slots()+slot_base(window_index())+label);}
            let wide=wide_component(label,global);
            if !wide {thin|=1u<<i;}
            else {
                var exterior=false;
                if label<perimeter(size()) {exterior=bit_set(flags(),global-slots());}
                else {exterior=bit_set(marks(),label);}
                if !exterior {token=area_token(label,global);}
            }
        }
        if all(q>=output_origin) && all(q<output_origin+output_size) {
            let at=q-output_origin;atomicStore(&coverage.values[at.y*output_size.x+at.x],token);
        }
    }
    let q=origin()+p;let word=q.y*mask_stride()+q.x/32u;
    region_mask[word]&=~thin;
}

@compute @workgroup_size(64)
fn mark_touched(@builtin(global_invocation_id) id: vec3<u32>, @builtin(num_workgroups) groups: vec3<u32>) {
    let p = window_word(id, groups);
    if p.y >= size().y { return; }
    let q = origin() + p;
    let stride = mask_stride();
    let seed_bits = region_mask[stride * params.extent_seed.y + q.y * stride + q.x / 32u];
    if seed_bits == 0u { return; }
    var previous = NONE;
    var label = NONE;
    for (var i = 0u; i < 32u && p.x + i < size().x; i++) {
        if (seed_bits & (1u << i)) == 0u { continue; }
        let parent = atomicLoad(&parents[local_index(p + vec2(i, 0u), size())]);
        if parent != previous { previous = parent; label = root(parent); }
        if label != NONE { set_bit(marks(), label); }
    }
}

@compute @workgroup_size(64)
fn marked_mask(@builtin(global_invocation_id) id: vec3<u32>, @builtin(num_workgroups) groups: vec3<u32>) {
    let p = window_word(id, groups);
    if p.y >= size().y { return; }
    let s = size();
    let border = perimeter(s);
    let joined = params.grid.y > 1u || params.grid.z > 1u;
    let base = slots() + slot_base(window_index());
    var packed = 0u;
    var previous = NONE;
    var marked = false;
    for (var i = 0u; i < 32u && p.x + i < s.x; i++) {
        let parent = atomicLoad(&parents[local_index(p + vec2(i, 0u), s)]);
        if parent != previous {
            previous = parent;
            let label = root(parent);
            if label == NONE { marked = false; }
            else if joined && label < border {
                let global = root(base + label);
                marked = global != NONE && bit_set(flags(), global - slots());
            } else {
                marked = bit_set(marks(), label);
            }
        }
        if marked { packed |= 1u << i; }
    }
    let q = origin() + p;
    region_mask[q.y * mask_stride() + q.x / 32u] = packed;
}
