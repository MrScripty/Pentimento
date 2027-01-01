//! Compare every value that graphs compute on the card with the processor.
use super::*;
use crate::{Lights, Material, Mesh, Scene};
use glam::{Affine3A, Quat};
use image::{ImageBuffer, Rgba};

const TYPES: [&str; 8] = [
    "float", "vector2", "vector3", "vector4", "color3", "color4", "integer", "boolean",
];

/// Each line is a node, its types, and its inputs. An input has the type of the node and
/// gets a varying value, unless it says otherwise.
const NODES: &str = "
add|subtract|multiply|divide|min|max|modulo|power|safepower ; float vector2 vector3 vector4 ; in1 in2
atan2 ; float vector2 vector3 ; iny inx
add|multiply|divide|power ; color3 color4 vector3 ; in1 in2:float
absval|floor|ceil|round|sin|cos|tan|asin|acos|sqrt|ln|exp|sign|normalize|fract ; float vector3 vector4 ; in
trianglewave ; float ; in
invert ; float color3 ; amount in
clamp|smoothstep ; float vector3 color4 ; in low high
clamp|smoothstep ; vector3 ; in low:float high:float
smoothstep ; float ; in low:float=0.25 high:float=0.25
remap ; float color3 ; in inlow inhigh outlow outhigh
range ; float color3 ; in inlow inhigh gamma outlow outhigh doclamp:boolean
contrast ; float color3 ; in amount pivot
luminance|rgbtohsv|hsvtorgb ; color3 color4 ; in
saturate ; color3 color4 ; in amount:float
hsvadjust ; color3 color4 ; in amount:vector3
premult|unpremult ; color4 ; in
inside|outside ; float color3 ; in mask:float
over|in|mask|matte|disjointover|out ; color4 ; fg bg mix:float
burn|dodge|mix|plus|minus|difference|screen|overlay ; float color3 color4 ; fg bg mix:float
mix ; color3 vector3 ; fg bg mix
dotproduct|distance ; float ; in1:vector3 in2:vector3
dotproduct|distance ; float ; in1:vector2 in2:vector2
crossproduct ; vector3 ; in1 in2
magnitude ; float ; in:vector4
magnitude ; float ; in:vector2
convert ; color3 color4 vector3 ; in:float
convert ; color4 ; in:color3
convert ; vector3 ; in:vector2
convert ; float ; in:integer
convert ; float integer ; in:boolean
convert ; boolean ; in:integer
convert ; vector3 ; in:color3
extract ; float ; in:vector4 index:integer=2
combine2 ; vector2 ; in1:float in2:float
combine3 ; vector3 color3 ; in1:float in2:float in3:float
combine4 ; vector4 color4 ; in1:float in2:float in3:float in4:float
combine2 ; color4 ; in1:color3 in2:float
combine2 ; vector4 ; in1:vector2 in2:vector2
swizzle ; color4 ; in:vector3 channels:string=zx1y
add|subtract ; integer ; in1 in2
floor|ceil|round ; integer ; in:float
and|or|xor ; boolean ; in1 in2
not ; boolean ; in
ifgreater|ifgreatereq|ifequal ; float color3 integer vector2 ; value1:float value2:float in1 in2
ifgreater|ifgreatereq|ifequal ; float vector4 ; value1:integer value2:integer in1 in2
ifequal ; color3 ; value1:boolean value2:boolean in1 in2
switch ; color3 float ; in1 in2 in3 in4 in5 which:float
switch ; vector2 ; in1 in2 in3 in4 which:integer
rotate2d ; vector2 ; in amount:float
rotate3d ; vector3 ; in amount:float axis
rotate3d ; vector3 ; in amount:float axis:vector3=0,0,0
reflect ; vector3 ; in normal
refract ; vector3 ; in normal ior:float
refract ; vector3 ; in:vector3=0.6,0,-0.8 normal:vector3=0,0,1 ior:float=0.7
place2d ; vector2 ; texcoord pivot scale rotate:float offset operationorder:integer=0
place2d ; vector2 ; texcoord pivot scale rotate:float offset operationorder:integer=1
position|normal|tangent|bitangent ; vector3 ; space:string=world
position|normal|tangent|bitangent ; vector3 ; space:string=object
transformpoint|transformvector|transformnormal ; vector3 ; in fromspace:string=object tospace:string=world
transformpoint|transformvector|transformnormal ; vector3 ; in fromspace:string=world tospace:string=object
texcoord ; vector2 ;
geomcolor ; color4 ;
time ; float ;
viewdirection ; vector3 ; space:string=world
viewdirection ; vector3 ; space:string=object
facingratio ; float ; normal:vector3
facingratio ; float ; faceforward:boolean=false invert:boolean=true
cellnoise2d ; float ; texcoord:vector2
cellnoise3d ; float ; position:vector3
noise2d ; float vector2 vector3 vector4 color3 ; texcoord:vector2 amplitude:float pivot:float
noise3d ; float vector2 vector3 vector4 color4 ; position:vector3 amplitude:float pivot:float
fractal2d ; float vector2 vector3 vector4 color3 ; texcoord:vector2 amplitude:float
fractal3d ; float vector2 vector3 vector4 color4 ; position:vector3 amplitude:float
fractal3d ; vector3 color4 ; position:vector3 octaves:integer=5 lacunarity:float=1.7 diminish:float=0.8
worleynoise2d ; float vector2 vector3 ; texcoord:vector2 jitter:float
worleynoise3d ; float vector2 vector3 ; position:vector3 jitter:float
worleynoise2d ; float vector3 ; texcoord:vector2 style:integer=1
worleynoise3d ; float vector3 ; position:vector3 style:integer=1
unifiednoise2d ; float ; texcoord:vector2 jitter:float=0.7 type:integer=0
unifiednoise2d ; float ; texcoord:vector2 jitter:float=0.7 type:integer=1
unifiednoise2d ; float ; texcoord:vector2 jitter:float=0.7 type:integer=2
unifiednoise2d ; float ; texcoord:vector2 jitter:float=0.7 type:integer=3
unifiednoise3d ; float ; position:vector3 jitter:float=0.7 type:integer=0 outmin:float=-1 outmax:float=2 clampoutput:boolean=false
unifiednoise3d ; float ; position:vector3 freq:vector3=2,3,4 offset:vector3=1,2,3 jitter:float=0.7 type:integer=1
unifiednoise3d ; float ; position:vector3 jitter:float=0.7 type:integer=2 style:integer=1
unifiednoise3d ; float ; position:vector3 jitter:float=0.7 type:integer=3 octaves:integer=4
randomfloat ; float ; in:float min:float max:float
randomfloat ; float ; in:integer seed:integer
randomcolor ; color3 ; in:float seed:integer
circle|hexagon|cloverleaf ; float ; texcoord:vector2 center:vector2=0.2,0.1 radius:float=0.8
line ; float ; texcoord:vector2 radius:float=0.5 point1:vector2=-0.4,0.2 point2:vector2=0.9,-0.6
tiledcircles|tiledhexagons|tiledcloverleafs ; color3 ; texcoord:vector2 uvtiling:vector2=2,3 size:float=0.5 staggered:boolean=true
tiledcircles|tiledhexagons|tiledcloverleafs ; color3 ; texcoord:vector2 uvtiling:vector2=2,3 size:float=0.5 staggered:boolean=false
grid|crosshatch ; color3 ; texcoord:vector2 uvtiling:vector2=2,3 uvoffset:vector2=0.3,0.1 thickness:float=0.3 staggered:boolean=true
grid|crosshatch ; color3 ; texcoord:vector2 uvtiling:vector2=2,3 thickness:float=0.3 staggered:boolean=false
checkerboard ; color3 ; color1 color2 uvtiling:vector2=3,4 texcoord:vector2
ramplr ; color3 float ; valuel valuer texcoord:vector2
ramptb ; vector4 ; valuet valueb texcoord:vector2
splitlr ; color3 ; valuel valuer center:float texcoord:vector2
splittb ; float ; valuet valueb center:float texcoord:vector2
ramp4 ; color4 ; valuetl valuetr valuebl valuebr texcoord:vector2
ramp ; color4 ; texcoord:vector2 type:integer=0 interpolation:integer=0 num_intervals:integer=3 interval1:float=-0.5 color1 interval2:float=0.1 color2 interval3:float=0.7 color3
ramp ; color4 ; texcoord:vector2 type:integer=1 interpolation:integer=1 num_intervals:integer=2 interval1:float=0.2 color1 interval2:float=0.7 color2
ramp ; color4 ; texcoord:vector2 type:integer=2 interpolation:integer=2 num_intervals:integer=2 interval1:float=0.2 color1 interval2:float=0.7 color2
ramp ; color4 ; texcoord:vector2 type:integer=3 color1 color2
colorcorrect ; color3 color4 ; in hue:float saturation:float gamma:float lift:float gain:float contrast:float contrastpivot:float exposure:float
image ; color3 color4 ; file:filename=byte@srgb_texture texcoord:vector2
image ; color3 ; file:filename=byte@lin_rec709 texcoord:vector2 uaddressmode:string=clamp vaddressmode:string=mirror
image ; vector4 float ; file:filename=byte texcoord:vector2 uaddressmode:string=mirror vaddressmode:string=clamp default
image ; color4 ; file:filename=fine@acescg texcoord:vector2 uaddressmode:string=constant vaddressmode:string=constant default
image ; color3 ; file:filename=hdr@lin_rec709 texcoord:vector2 filtertype:string=closest
image ; vector2 color4 ; file:filename=tile.<UDIM> texcoord:vector2 default uaddressmode:string=constant
tiledimage ; color3 ; file:filename=byte@srgb_texture texcoord:vector2 uvtiling:vector2=2,3 uvoffset:vector2=0.3,0.2 realworldimagesize:vector2=1,2 realworldtilesize:vector2=2,1
latlongimage ; color3 ; file:filename=hdr@lin_rec709 viewdir:vector3 rotation:float=30
triplanarprojection ; color3 vector3 ; filex:filename=byte filey:filename=fine filez:filename=hdr position:vector3 normal:vector3 blend:float=0.4 upaxis:integer=0
triplanarprojection ; float ; filex:filename=byte filey:filename=fine filez:filename=hdr position:vector3 upaxis:integer=1 filtertype:string=closest
triplanarprojection ; color4 ; filex:filename=byte filez:filename=hdr default position:vector3 normal:vector3 upaxis:integer=2
hextiledimage ; color3 color4 ; file:filename=fine texcoord:vector2 tiling:vector2=2,3 rotation:float=0 scale:float=0 offset:float=0 falloff:float=0.7 falloffcontrast:float=0.6
hextilednormalmap ; vector3 ; file:filename=fine texcoord:vector2 tiling:vector2=2,3 rotation:float=0 scale:float=0 offset:float=0 strength:float=0.8 flip_g:boolean=true falloff:float=0.3
hextiledimage ; color3 color4 ; file:filename=calm texcoord:vector2 tiling:vector2=2,3 rotation:float=0.7 rotationrange:vector2=-90,120 scale:float=0.5 scalerange:vector2=0.5,2 offset:float=0.8 offsetrange:vector2=0,1 falloff:float=0.7 falloffcontrast:float=0.6
hextilednormalmap ; vector3 ; file:filename=calm texcoord:vector2 tiling:vector2=2,3 rotation:float=0.7 strength:float=0.8 flip_g:boolean=true falloff:float=0.3
normalmap ; vector3 ; in scale:float
normalmap ; vector3 ; in scale:vector2 normal tangent bitangent
heighttonormal ; vector3 ; in:float scale:float=3
bump ; vector3 ; height:float scale:float=0.5
";

/// Graphs that one line cannot tell.
const CHAINS: [(&str, &str, &str); 8] = [
    (
        "blurred",
        "color3",
        r#"<image name="pixels" type="color3"><input name="file" type="filename" value="byte"/>
             <input name="texcoord" type="vector2" nodename="vector2_0"/></image>
           <blur name="result" type="color3"><input name="in" type="color3" nodename="pixels"/>
             <input name="size" type="float" value="0.6"/>
             <input name="filtertype" type="string" value="gaussian"/></blur>"#,
    ),
    (
        "blurred tiles",
        "float",
        r#"<image name="pixels" type="float"><input name="file" type="filename" value="tile.&lt;UDIM>"/>
             <input name="texcoord" type="vector2" nodename="vector2_0"/></image>
           <blur name="result" type="float"><input name="in" type="float" nodename="pixels"/>
             <input name="size" type="float" nodename="float_1"/></blur>"#,
    ),
    (
        "height of a picture",
        "vector3",
        r#"<image name="pixels" type="float"><input name="file" type="filename" value="fine"/>
             <input name="texcoord" type="vector2" nodename="vector2_0"/></image>
           <heighttonormal name="result" type="vector3"><input name="in" type="float" nodename="pixels"/>
             <input name="texcoord" type="vector2" nodename="vector2_0"/></heighttonormal>"#,
    ),
    (
        "matrices of four rows",
        "float",
        r#"<creatematrix name="flat" type="matrix44">
             <input name="in1" type="vector4" nodename="vector4_0"/><input name="in2" type="vector4" nodename="vector4_1"/>
             <input name="in3" type="vector4" nodename="vector4_2"/><input name="in4" type="vector4" nodename="vector4_3"/></creatematrix>
           <add name="a" type="matrix44"><input name="in1" type="matrix44" nodename="flat"/>
             <input name="in2" type="matrix44" value="5,0,0,0,0,6,0,0,0,0,7,0,0,0,0,8"/></add>
           <invertmatrix name="b" type="matrix44"><input name="in" type="matrix44" nodename="a"/></invertmatrix>
           <transpose name="c" type="matrix44"><input name="in" type="matrix44" nodename="b"/></transpose>
           <multiply name="d" type="matrix44"><input name="in1" type="matrix44" nodename="a"/><input name="in2" type="matrix44" nodename="c"/></multiply>
           <add name="e" type="matrix44"><input name="in1" type="matrix44" nodename="a"/><input name="in2" type="float" nodename="float_0"/></add>
           <divide name="f" type="matrix44"><input name="in1" type="matrix44" nodename="d"/><input name="in2" type="matrix44" nodename="a"/></divide>
           <subtract name="g" type="matrix44"><input name="in1" type="matrix44" nodename="f"/><input name="in2" type="matrix44" nodename="e"/></subtract>
           <determinant name="result" type="float"><input name="in" type="matrix44" nodename="g"/></determinant>"#,
    ),
    (
        "a matrix moves a point",
        "vector3",
        r#"<creatematrix name="a" type="matrix33">
             <input name="in1" type="vector3" nodename="vector3_0"/><input name="in2" type="vector3" nodename="vector3_1"/>
             <input name="in3" type="vector3" nodename="vector3_2"/></creatematrix>
           <invertmatrix name="b" type="matrix33"><input name="in" type="matrix33" nodename="a"/></invertmatrix>
           <transformmatrix name="result" type="vector3"><input name="in" type="vector3" nodename="vector3_3"/>
             <input name="mat" type="matrix33" nodename="b"/></transformmatrix>"#,
    ),
    (
        "a singular matrix",
        "float",
        r#"<creatematrix name="a" type="matrix33">
             <input name="in1" type="vector3" value="1,2,3"/><input name="in2" type="vector3" value="2,4,6"/>
             <input name="in3" type="vector3" nodename="vector3_2"/></creatematrix>
           <invertmatrix name="b" type="matrix33"><input name="in" type="matrix33" nodename="a"/></invertmatrix>
           <determinant name="result" type="float"><input name="in" type="matrix33" nodename="b"/></determinant>"#,
    ),
    (
        "large whole numbers",
        "integer",
        r#"<add name="a" type="integer"><input name="in1" type="integer" value="2147483000"/>
             <input name="in2" type="integer" nodename="integer_0"/></add>
           <subtract name="b" type="integer"><input name="in1" type="integer" value="-5"/>
             <input name="in2" type="integer" nodename="a"/></subtract>
           <ifgreater name="result" type="integer"><input name="value1" type="integer" nodename="a"/>
             <input name="value2" type="integer" value="2147483001"/><input name="in1" type="integer" nodename="b"/>
             <input name="in2" type="integer" nodename="a"/></ifgreater>"#,
    ),
    (
        "nothing divided by nothing",
        "vector3",
        r#"<subtract name="a" type="vector3"><input name="in1" type="vector3" nodename="vector3_0"/>
             <input name="in2" type="vector3" nodename="vector3_0"/></subtract>
           <divide name="b" type="vector3"><input name="in1" type="vector3" nodename="a"/>
             <input name="in2" type="vector3" nodename="a"/></divide>
           <normalize name="c" type="vector3"><input name="in" type="vector3" nodename="b"/></normalize>
           <power name="result" type="vector3"><input name="in1" type="vector3" nodename="c"/>
             <input name="in2" type="vector3" nodename="b"/></power>"#,
    ),
];

fn port(name: &str, t: &str, value: &str) -> String {
    format!(r#"<input name="{name}" type="{t}" {value}/>"#)
}

/// Four values of each type that vary over the surface.
fn shared() -> String {
    let mut out = String::from(
        r#"<position name="here" type="vector3"><input name="space" type="string" value="world"/></position>"#,
    );
    for k in 0..4 {
        let shift = format!(r#"value="{}.3,{}.7,{}.1""#, 3 * k, k + 1, 7 - k);
        let here = port("in1", "vector3", r#"nodename="here""#);
        out += &format!(
            r#"<add name="at_{k}" type="vector3">{here}{}</add>"#,
            port("in2", "vector3", &shift)
        );
        let at = port("in", "vector3", &format!(r#"nodename="at_{k}""#));
        out += &format!(r#"<sin name="sway_{k}" type="vector3">{at}</sin>"#);
        let sway = port("in1", "vector3", &format!(r#"nodename="sway_{k}""#));
        let size = port("in2", "float", r#"value="2.1""#);
        out += &format!(r#"<multiply name="wave_{k}" type="vector3">{sway}{size}</multiply>"#);
        let wave = port("in", "vector3", &format!(r#"nodename="wave_{k}""#));
        for (t, channels) in TYPES.iter().zip(["z", "yx", "xyz", "zyxz", "yzx", "xzyx"]) {
            let channels = port("channels", "string", &format!(r#"value="{channels}""#));
            out += &format!(r#"<swizzle name="{t}_{k}" type="{t}">{wave}{channels}</swizzle>"#);
        }
        let many = port("in2", "float", r#"value="5""#);
        let one = port("in1", "float", &format!(r#"nodename="float_{k}""#));
        out += &format!(r#"<multiply name="many_{k}" type="float">{one}{many}</multiply>"#);
        let many = port("in", "float", &format!(r#"nodename="many_{k}""#));
        out += &format!(r#"<floor name="integer_{k}" type="integer">{many}</floor>"#);
        let one = port("value1", "float", &format!(r#"nodename="float_{k}""#));
        let zero = port("value2", "float", r#"value="0.1""#);
        out += &format!(r#"<ifgreater name="boolean_{k}" type="boolean">{one}{zero}</ifgreater>"#);
    }
    out
}

fn document(nodes: &str, t: &str) -> String {
    let (between, t) = match t {
        "vector2" => (
            r#"<convert name="wide" type="vector3"><input name="in" type="vector2" nodename="result"/></convert>"#,
            "vector3",
        ),
        other => ("", other),
    };
    let last = if between.is_empty() { "result" } else { "wide" };
    format!(
        r#"<materialx version="1.39">{}{nodes}{between}
        <convert name="shader" type="surfaceshader" nodedef="ND_convert_{t}_surfaceshader">
        <input name="in" type="{t}" nodename="{last}"/></convert></materialx>"#,
        shared()
    )
}

fn pictures() -> HashMap<String, MaterialImage> {
    let noise = |x: u32, y: u32, c: u32| ((x * 7 + y * 13 + c * 29 + x * y * 5) % 97) as f32 / 96.;
    let byte = |seed: u32| {
        DynamicImage::ImageRgba8(ImageBuffer::from_fn(6, 5, |x, y| {
            Rgba([0, 1, 2, 3].map(|c| (noise(x + seed, y, c) * 255.) as u8))
        }))
    };
    let fine = ImageBuffer::from_fn(9, 8, |x, y| {
        Rgba([0, 1, 2, 3].map(|c| (noise(x, y, c) * 65535.) as u16))
    });
    let calm =
        ImageBuffer::from_fn(9, 8, |x, y| {
            Rgba([0, 1, 2, 3].map(|c| {
                (noise(x, y, c) * 6000.) as u16 + [30000, 30000, 59000, 40000][c as usize]
            }))
        });
    let hdr = ImageBuffer::from_fn(7, 4, |x, y| {
        Rgba([0, 1, 2, 3].map(|c| noise(x, y, c) * 9. - 2.))
    });
    let all = [
        ("byte", byte(0)),
        ("fine", DynamicImage::ImageRgba16(fine)),
        ("calm", DynamicImage::ImageRgba16(calm)),
        ("hdr", DynamicImage::ImageRgba32F(hdr)),
        ("tile.1001", byte(1)),
        ("tile.1002", byte(2)),
        ("tile.1012", byte(3)),
    ];
    all.map(|(name, image)| {
        let image = MaterialImage::inline(Arc::new(image), false, false);
        (name.to_owned(), image)
    })
    .into()
}

fn graphs() -> Vec<(String, MaterialX)> {
    let pictures = pictures();
    let mut texts: Vec<(String, String)> = Vec::new();
    for line in NODES.lines().filter(|l| !l.is_empty()) {
        let parts: Vec<_> = line.split(';').map(str::trim).collect();
        for kind in parts[0].split('|') {
            for t in parts[1].split(' ') {
                let mut ports = String::new();
                for (k, text) in parts[2].split_whitespace().enumerate() {
                    let (head, value) = match text.split_once('=') {
                        Some((head, value)) => (head, Some(value)),
                        None => (text, None),
                    };
                    let (name, of) = head.split_once(':').unwrap_or((head, t));
                    ports += &match value.map(|v| v.split_once('@').unwrap_or((v, ""))) {
                        None => port(name, of, &format!(r#"nodename="{of}_{}""#, k % 4)),
                        Some((v, "")) => {
                            port(name, of, &format!(r#"value="{}""#, v.replace('<', "&lt;")))
                        }
                        Some((v, space)) => {
                            port(name, of, &format!(r#"value="{v}" colorspace="{space}""#))
                        }
                    };
                }
                let node = format!(r#"<{kind} name="result" type="{t}">{ports}</{kind}>"#);
                texts.push((format!("{kind} {t}: {}", parts[2]), document(&node, t)));
            }
        }
    }
    for (label, t, nodes) in CHAINS {
        texts.push((label.into(), document(nodes, t)));
    }
    let mut out = Vec::new();
    let mut refused = Vec::new();
    for (label, text) in texts {
        match MaterialX::with_managed_images(&text, None, &pictures) {
            Ok(graph) => out.push((label, graph)),
            Err(error) => refused.push(format!("{label}: {error}")),
        }
    }
    assert!(refused.is_empty(), "\n{}", refused.join("\n"));
    out
}

/// A wavy sheet that is turned and stretched.
fn studio(space: ColorSpace) -> crate::Studio {
    let place = Affine3A::from_scale_rotation_translation(
        Vec3::new(1.5, 0.8, -2.),
        Quat::from_rotation_x(0.7) * Quat::from_rotation_z(2.1),
        Vec3::new(0.4, -1.2, 2.3),
    );
    let turn = place.matrix3.inverse().transpose();
    let mut mesh = Mesh::default();
    for i in 0..20u32 {
        let (x, y) = ((i % 5) as f32, (i / 5) as f32);
        let p = Vec3::new(x - 2., y - 1.5, 0.3 * (x * 1.3 + y).sin());
        mesh.positions.push(place.transform_point3(p).to_array());
        let normal = Vec3::new(-0.39 * (x * 1.3 + y).cos(), -0.3 * (x * 1.3 + y).cos(), 1.);
        mesh.normals.push((turn * normal).normalize().to_array());
        mesh.uvs.push([x * 0.9 - 1.7, 2.3 - y * 1.1]);
        mesh.colors.push([x * 0.2, y * 0.3, 0.5, 1. - x * 0.1]);
        if x < 4. && y < 3. {
            mesh.indices.extend([i, i + 1, i + 6, i, i + 6, i + 5]);
        }
    }
    let scene = Scene {
        meshes: vec![mesh],
        materials: vec![Material::default()],
        ..Default::default()
    };
    let mut studio = crate::Studio::new(scene, Lights::default()).unwrap();
    studio.working_space = space;
    studio.objects[0].world_from_local = place;
    studio.objects[0].seconds = 1.75;
    studio
}

#[test]
#[ignore = "needs a GPU"]
fn every_value_of_a_graph_is_the_same_on_the_card() {
    let graphs = graphs();
    println!("{} graphs", graphs.len());
    let weights = [
        Vec3::new(0.31, 0.27, 0.42),
        Vec3::new(0.83, 0.06, 0.11),
        Vec3::new(0.09, 0.58, 0.33),
        Vec3::new(0.21, 0.74, 0.05),
    ];
    let mut wrong = Vec::new();
    for space in [ColorSpace::Rec709, ColorSpace::AcesCg] {
        let studio = studio(space);
        let object = &studio.objects[0];
        for part in graphs.chunks(24) {
            let started = std::time::Instant::now();
            let programs: Vec<_> = part.iter().map(|(_, graph)| graph).collect();
            let (faces, found) = crate::gpu::path::probe(&studio, &programs, &weights).unwrap();
            println!("{} and more in {:.1?}", part[0].0, started.elapsed());
            for ((label, graph), values) in part.iter().zip(found) {
                let code = &graph.0.code;
                // The first value that differs at each place.
                let mut bad: HashMap<usize, Vec<String>> = HashMap::new();
                for (site, values) in values.chunks(code.len()).enumerate() {
                    let barycentric = weights[site / faces.len()];
                    let face = faces[site % faces.len()];
                    let [a, b, c] = object.surface.face_positions(face);
                    let point = SurfacePoint {
                        face,
                        barycentric,
                        position: a * barycentric.x + b * barycentric.y + c * barycentric.z,
                    };
                    let sample = Sample {
                        object,
                        point: &point,
                        normal: object.normal(&point, 0.).unwrap(),
                        seconds: object.seconds,
                        moment: 0.,
                        working_space: space,
                        view: object.normal(&point, 0.).unwrap(),
                    };
                    let mut registers = vec![Vec4::ZERO; code.len()];
                    Program::evaluate(code, &sample, &mut registers);
                    // The random numbers of a hexagon have no more digits than this.
                    let most = if label.contains("filename=calm") {
                        1e-2
                    } else {
                        2e-3
                    };
                    let close = |(a, b): (&Vec4, &Vec4)| {
                        ((a - b).abs() / (1. + a.abs())).max_element() < most
                    };
                    if let Some(i) = registers.iter().zip(values).position(|v| !close(v)) {
                        bad.entry(i)
                            .or_default()
                            .push(format!("{} not {}", values[i], registers[i]));
                    }
                }
                let count: usize = bad.values().map(Vec::len).sum();
                // Rounding decides at the edge of a step.
                if count > 2 {
                    for (i, all) in bad {
                        wrong.push(format!(
                            "{label} in {space:?}: value {i} at {} places, {}",
                            all.len(),
                            all[0]
                        ));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// Compiling takes seconds, which is too slow while somebody drags a slider.
#[test]
fn another_number_leaves_the_text_as_it_is() {
    let write = |coat: f32, roughness: f32| {
        let graph = MaterialX::parse(&format!(
            r#"<materialx version="1.39"><standard_surface name="s" type="surfaceshader">
            <input name="coat" type="float" value="{coat}"/>
            <input name="base_color" type="color3" value="{roughness}, 0.2, 0.1"/>
            <input name="specular_roughness" type="float" value="{roughness}"/></standard_surface>
            <surfacematerial name="m" type="material">
            <input name="surfaceshader" type="surfaceshader" nodename="s"/></surfacematerial></materialx>"#
        ), None)
        .unwrap();
        let mut writer = Writer::new(ColorSpace::AcesCg, 0);
        writer.add(&graph).unwrap();
        let written = writer.finish();
        (written.text, written.numbers)
    };
    let (first, second) = (write(0.5, 0.3), write(0.7, 0.4));
    assert!(first.0 == second.0);
    assert_eq!(first.1.len(), second.1.len());
    assert_ne!(first.1, second.1);
    // A part that is switched off costs nothing, so it is another text.
    assert!(first.0 != write(0., 0.3).0);
}
