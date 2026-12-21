//! Common XY grid, arbitrary frame depths. Keep the aligned pipeline independent.
pub(super) const SOURCE: &str = r#"
// Load the eight corners once per interval, not once per cubic probe.
fn corners(c: vec2<i32>, z: u32) -> vec4<f64> {
    let x = min(c.x+1,i32(p[4]));
    let y = min(c.y+1,i32(p[5]));
    return vec4<f64>(read_hu(c.x,c.y,z),read_hu(x,c.y,z),read_hu(c.x,y,z),read_hu(x,y,z));
}
struct Cell {
    a: vec4<f64>, b: vec4<f64>, base: vec3<f64>, slope: vec3<f64>, span: f64
}
fn snap(v: f64, tol: f64) -> f64 {
    if v <= tol { return 0.0lf; }
    if v >= 1.0lf-tol { return 1.0lf; }
    return v;
}
fn probe(cell: Cell, t: f64) -> f64 {
    let v = cell.base + t*cell.slope;
    let x = snap(v.x,p[6]);
    let y = snap(v.y,p[7]);
    let z = snap(v.z/cell.span,p[19]/cell.span);
    let a = cell.a;
    let b = cell.b;
    return lerp(lerp(lerp(a.x,a.y,x),lerp(a.z,a.w,x),y),
                lerp(lerp(b.x,b.y,x),lerp(b.z,b.w,x),y),z);
}
fn candidate(cell: Cell, peak: f64, u: f64) -> f64 {
    if u >= -1.0lf && u <= 4.0lf { return max(peak,probe(cell,0.2lf+0.2lf*u)); }
    return peak;
}
// Same four interior samples and stable derivative roots as CPU process_cell.
fn cell_peak(cell: Cell, initial: f64) -> f64 {
    let v0 = probe(cell,0.2lf);
    let v1 = probe(cell,0.4lf);
    let v2 = probe(cell,0.6lf);
    let v3 = probe(cell,0.8lf);
    var peak = max(initial,max(probe(cell,0.0lf),probe(cell,1.0lf)));
    peak = max(peak,max(max(v0,v1),max(v2,v3)));
    let d2 = v2-2.0lf*v1+v0;
    let d3 = v3-3.0lf*v2+3.0lf*v1-v0;
    let a = d3*0.5lf;
    let b = d2-d3;
    let c = v1-v0-d2*0.5lf+d3/3.0lf;
    if a == 0.0lf {
        if b != 0.0lf { peak = candidate(cell,peak,-c/b); }
    } else {
        let disc = b*b-4.0lf*a*c;
        if disc >= 0.0lf {
            let root = sqrt(disc);
            let h = -0.5lf*(b+select(-root,root,b>=0.0lf));
            if h == 0.0lf { return candidate(cell,peak,-b/(2.0lf*a)); }
            peak = candidate(cell,peak,h/a);
            peak = candidate(cell,peak,c/h);
        }
    }
    return peak;
}
fn project(i: u32, q: vec3<f64>, center: u32, other: u32) {
    let last = u32(p[2])-1u;
    let k = 21u+3u*u32(p[2]);
    var dir = vec3<f64>(p[k],p[k+1u],p[k+2u]);
    // The slab is symmetric. Traverse in increasing physical depth.
    if dir.z < 0.0lf { dir = -dir; }
    let base = vec3<f64>(xy(q,center),q.z);
    let lo = vec3<f64>(-p[6],-p[7],depth(0u));
    let hi = vec3<f64>(p[4]+p[6],p[5]+p[7],depth(last));
    var s = -p[3];
    var end = p[3];
    for (var j = 0u; j < 3u; j++) {
        if dir[j] == 0.0lf { continue; }
        let a = (lo[j]-base[j])/dir[j];
        let b = (hi[j]-base[j])/dir[j];
        s = max(s,min(a,b));
        end = min(end,max(a,b));
    }
    if end <= s { return; }
    let start = base+s*dir;
    var z = lower(start.z);
    var knot = vec2<f64>(0.0lf);
    for (var j = 0u; j < 2u; j++) {
        if dir[j] > 0.0lf { knot[j] = max(1.0lf,floor(start[j])+1.0lf); }
        if dir[j] < 0.0lf { knot[j] = min(p[4u+j]-1.0lf,ceil(start[j])-1.0lf); }
    }
    let zero = vec2<f64>(0.0lf);
    let last_cell = max(zero,vec2<f64>(p[4],p[5])-vec2<f64>(1.0lf));
    var peak = -1.0e100lf;
    while s < end {
        var crossing = vec3<f64>(end);
        for (var j = 0u; j < 2u; j++) {
            if knot[j] > 0.0lf && knot[j] < p[4u+j] {
                crossing[j] = (knot[j]-base[j])/dir[j];
            }
        }
        if dir.z > 0.0lf && z+1u < last { crossing.z = (depth(z+1u)-base.z)/dir.z; }
        let next = min(end,min(crossing.x,min(crossing.y,crossing.z)));
        if next > s {
            let mid = base+((s+next)*0.5lf)*dir;
            let c = vec2<i32>(clamp(floor(mid.xy),zero,last_cell));
            let origin = vec3<f64>(vec2<f64>(c),depth(z));
            let cell = Cell(corners(c,z),corners(c,z+1u),base+s*dir-origin,(next-s)*dir,depth(z+1u)-depth(z));
            peak = cell_peak(cell,peak);
            s = next;
        }
        if s >= end { break; }
        // Advance all tied crossings, including roundoff at the start knot.
        if crossing.x <= s { knot.x += sign(dir.x); }
        if crossing.y <= s { knot.y += sign(dir.y); }
        if crossing.z <= s { z += 1u; }
    }
    image[i] = peak;
}
"#;
