//! Inline WGSL so the native Cargo-only Nix source filter includes it.
pub(super) const COMMON: &str = r#"
@group(0) @binding(0) var hu: texture_3d<u32>;
@group(0) @binding(1) var<storage, read> p: array<f64>;
@group(0) @binding(2) var<storage, read_write> image: array<f64>;

// Header and per-frame records are packed by parameters() in gpu.rs.
fn depth(z: u32) -> f64 { return p[20u + 3u*z]; }
fn xy(q: vec3<f64>, z: u32) -> vec2<f64> {
    let k = 21u + 3u*z;
    return q.xy - vec2<f64>(p[k], p[k+1u]);
}
fn lower(d: f64) -> u32 {
    var a = 0u;
    var b = u32(p[2])-1u;
    while b-a > 1u {
        let mid = (a+b)/2u;
        if depth(mid) <= d { a = mid; } else { b = mid; }
    }
    return a;
}
fn covered(v: vec2<f64>) -> bool {
    return v.x >= -p[6] && v.y >= -p[7] && v.x <= p[4]+p[6] && v.y <= p[5]+p[7];
}
fn read_hu(x: i32, y: i32, z: u32) -> f64 {
    return f64(bitcast<f32>(textureLoad(hu, vec3<i32>(x,y,i32(z)),0).x));
}
fn lerp(a: f64, b: f64, t: f64) -> f64 { return a + (b-a)*t; }
fn sample_frame(v: vec2<f64>, z: u32) -> f64 {
    var x = clamp(v.x,0.0lf,p[4]);
    var y = clamp(v.y,0.0lf,p[5]);
    if abs(x-round(x)) <= p[6] { x = round(x); }
    if abs(y-round(y)) <= p[7] { y = round(y); }
    let i = i32(x);
    let j = i32(y);
    let a = read_hu(i,j,z);
    var top = a;
    if x > f64(i) { top = lerp(a,read_hu(i+1,j,z),x-f64(i)); }
    if y == f64(j) { return top; }
    var bottom = read_hu(i,j+1,z);
    if x > f64(i) { bottom = lerp(bottom,read_hu(i+1,j+1,z),x-f64(i)); }
    return lerp(top,bottom,y-f64(j));
}
@compute @workgroup_size(8,8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= u32(p[0]) || id.y >= u32(p[1]) { return; }
    let i = id.y*u32(p[0])+id.x;
    image[i] = -1.0e100lf;
    let q = vec3<f64>(p[10],p[11],p[12]) +
        f64(id.x)*vec3<f64>(p[13],p[14],p[15]) +
        f64(id.y)*vec3<f64>(p[16],p[17],p[18]);
    if q.z < depth(0u)-p[19] || q.z > depth(u32(p[2])-1u)+p[19] { return; }
    var z = lower(q.z);
    var other = z+1u;
    if abs(q.z-depth(z)) <= p[19] { other = z; }
    else if abs(q.z-depth(other)) <= p[19] { z = other; }
    if !covered(xy(q,z)) || !covered(xy(q,other)) { return; }
    project(i,q,z,other);
}
"#;

pub(super) const ALIGNED: &str = r#"
struct Reduction { peak: f64, integral: f64, length: f64 }
fn add(r: Reduction, a: f64, b: f64, width: f64) -> Reduction {
    return Reduction(max(r.peak,max(a,b)),r.integral+(a+b)*0.5lf*width,r.length+width);
}
// A normal ray is linear between actual frame depths, even with shifted IPPs.
fn axial(q: vec3<f64>, initial: Reduction) -> Reduction {
    var r = initial;
    let lo = max(depth(0u), q.z-p[3]);
    let hi = min(depth(u32(p[2])-1u), q.z+p[3]);
    var z = lower(lo);
    // Common in-plane grid: clip only the two boundary cells. Interior
    // maximum needs one load and no physical-depth division per knot.
    let v = xy(q,z);
    if p[20u+3u*u32(p[2])] > 0.0lf && all(abs(v-round(v))<=vec2<f64>(p[6],p[7])) {
        let c = vec2<i32>(round(v));
        var prev = read_hu(c.x,c.y,z);
        while z+1u < u32(p[2]) && depth(z) < hi {
            let b = read_hu(c.x,c.y,z+1u);
            let d = depth(z);
            let e = depth(z+1u);
            var left = prev;
            var right = b;
            if lo>d { left = lerp(prev,b,(lo-d)/(e-d)); }
            if hi<e { right = lerp(prev,b,(hi-d)/(e-d)); }
            r = add(r,left,right,min(hi,e)-max(lo,d));
            prev = b;
            z += 1u;
        }
        return r;
    }
    var a = sample_frame(xy(q,z),z);
    while z+1u < u32(p[2]) && depth(z) < hi {
        let b = sample_frame(xy(q,z+1u),z+1u);
        if covered(xy(q,z)) && covered(xy(q,z+1u)) {
            let d = depth(z);
            let step = depth(z+1u)-d;
            let l = max(lo,d);
            let h = min(hi,depth(z+1u));
            r = add(r,lerp(a,b,(l-d)/step),lerp(a,b,(h-d)/step),h-l);
        }
        a = b;
        z += 1u;
    }
    return r;
}
fn along(a: vec2<f64>, b: vec2<f64>, z: u32, other: u32, t: f64, delta: vec2<f64>) -> f64 {
    let first = sample_frame(a+delta,z);
    if z == other { return first; }
    return lerp(first,sample_frame(b+delta,other),t);
}
// Intersect both footprints and merge both frames' voxel knots BEFORE MIP.
fn transverse(q: vec3<f64>, z: u32, other: u32, initial: Reduction) -> Reduction {
    var r = initial;
    let a = xy(q,z);
    let b = xy(q,other);
    let axis = u32(p[8]);
    var dir = vec2<f64>(0.0lf);
    dir[axis] = 1.0lf;
    var t = 0.0lf;
    if other != z { t = (q.z-depth(z))/(depth(other)-depth(z)); }
    var s = max(-p[3],-min(a[axis],b[axis]));
    let end = min(p[3],p[4u+axis]-max(a[axis],b[axis]));
    var na = floor(a[axis]+s)+1.0lf-a[axis];
    var nb = floor(b[axis]+s)+1.0lf-b[axis];
    var v = along(a,b,z,other,t,s*dir);
    // A common orthogonal grid has one sequence of integer knots.
    // Interpolate depths before reducing even in this specialized loop.
    let across = 1u-axis;
    if all(a==b) && abs(a[across]-round(a[across])) <= p[6u+across] && end>s {
        var c = vec2<i32>(round(a));
        var j = i32(floor(a[axis]+s))+1;
        while f64(j) < a[axis]+end {
            c[axis] = j;
            var w = read_hu(c.x,c.y,z);
            if z!=other { w = lerp(w,read_hu(c.x,c.y,other),t); }
            let pos = f64(j)-a[axis];
            r = add(r,v,w,pos-s);
            s = pos;
            v = w;
            j += 1;
        }
        return add(r,v,along(a,b,z,other,t,end*dir),end-s);
    }
    while s < end {
        let next = min(end,min(na,nb));
        if next > s {
            let w = along(a,b,z,other,t,next*dir);
            r = add(r,v,w,next-s);
            v = w;
            s = next;
        }
        if na <= s { na += 1.0lf; }
        if nb <= s { nb += 1.0lf; }
    }
    return r;
}
fn project(i: u32, q: vec3<f64>, z: u32, other: u32) {
    var r = Reduction(-1.0e100lf,0.0lf,0.0lf);
    if p[8] == 2.0lf { r = axial(q,r); }
    else { r = transverse(q,z,other,r); }
    if r.length > 0.0lf {
        if p[9] > 0.0lf { image[i] = r.peak; }
        else { image[i] = r.integral/r.length; }
    }
}
"#;
