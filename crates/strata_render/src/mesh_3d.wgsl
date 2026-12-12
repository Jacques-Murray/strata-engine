// Strata 3D mesh shader: metallic-roughness PBR (FR-6.4).
//
// group(0): the frame (camera, lights). group(1): the material. Vertex buffer 0 holds the mesh
// vertices; buffer 1 one instance per draw: the model matrix and the normal matrix.
//
// Lighting is Cook-Torrance: GGX distribution, height-correlated Smith visibility and Schlick
// Fresnel, over a Lambertian diffuse term. Light intensities are relative: a light of
// intensity 1 lights a white matte surface facing it to full white. The ambient term is a
// sky/ground hemisphere. The result is tone mapped with Khronos PBR Neutral, which leaves
// colours below about 0.76 as they are.

struct Camera {
    view_proj: mat4x4<f32>,
    position: vec4<f32>,
};
@group(0) @binding(0) var<uniform> camera: Camera;

const MAX_DIRECTIONAL_LIGHTS: u32 = 4u;
const MAX_POINT_LIGHTS: u32 = 32u;

struct DirectionalLight {
    // Unit direction towards the light.
    to_light: vec4<f32>,
    // Colour × intensity.
    radiance: vec4<f32>,
};

struct PointLight {
    // Position in xyz, range in w (0: no limit).
    position_range: vec4<f32>,
    radiance: vec4<f32>,
};

struct Lights {
    sky: vec4<f32>,
    ground: vec4<f32>,
    // Directional and point light counts in x and y.
    counts: vec4<u32>,
    directional: array<DirectionalLight, MAX_DIRECTIONAL_LIGHTS>,
    point: array<PointLight, MAX_POINT_LIGHTS>,
};
@group(0) @binding(1) var<uniform> lights: Lights;

struct Material {
    base_color: vec4<f32>,
    // Emissive colour in rgb.
    emissive: vec4<f32>,
    // Metallic, roughness, normal scale, occlusion strength.
    params: vec4<f32>,
};
@group(1) @binding(0) var<uniform> material: Material;
// sRGB: decoded to linear when sampled.
@group(1) @binding(1) var base_color_texture: texture_2d<f32>;
@group(1) @binding(2) var material_sampler: sampler;
// Linear, as in glTF: roughness in green, metallic in blue.
@group(1) @binding(3) var metallic_roughness_texture: texture_2d<f32>;
// Linear tangent-space normals; green points up the image.
@group(1) @binding(4) var normal_texture: texture_2d<f32>;
// Linear ambient occlusion in red.
@group(1) @binding(5) var occlusion_texture: texture_2d<f32>;
// sRGB.
@group(1) @binding(6) var emissive_texture: texture_2d<f32>;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) tangent: vec4<f32>,
};

struct InstanceInput {
    @location(4) model_0: vec4<f32>,
    @location(5) model_1: vec4<f32>,
    @location(6) model_2: vec4<f32>,
    @location(7) model_3: vec4<f32>,
    @location(8) normal_0: vec3<f32>,
    @location(9) normal_1: vec3<f32>,
    @location(10) normal_2: vec3<f32>,
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    // World tangent in xyz; w is the bitangent sign, flipped for mirrored instances.
    @location(3) world_tangent: vec4<f32>,
};

@vertex
fn vs_main(vertex: VertexInput, instance: InstanceInput) -> VertexOutput {
    let model = mat4x4<f32>(instance.model_0, instance.model_1, instance.model_2, instance.model_3);
    let linear = mat3x3<f32>(instance.model_0.xyz, instance.model_1.xyz, instance.model_2.xyz);
    let normal_matrix = mat3x3<f32>(instance.normal_0, instance.normal_1, instance.normal_2);
    let world = model * vec4<f32>(vertex.position, 1.0);
    // A mirroring transform turns the tangent frame inside out; flipping the bitangent puts
    // it back.
    let mirror = select(1.0, -1.0, determinant(linear) < 0.0);
    var out: VertexOutput;
    out.clip_position = camera.view_proj * world;
    out.world_position = world.xyz;
    out.world_normal = normal_matrix * vertex.normal;
    out.uv = vertex.uv;
    out.world_tangent = vec4<f32>(linear * vertex.tangent.xyz, vertex.tangent.w * mirror);
    return out;
}

const PI: f32 = 3.14159265358979;
const MIN_ROUGHNESS: f32 = 0.045;

// GGX / Trowbridge-Reitz normal distribution.
fn distribution_ggx(n_dot_h: f32, alpha: f32) -> f32 {
    let a2 = alpha * alpha;
    let d = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
    return a2 / (PI * d * d);
}

// Height-correlated Smith-GGX visibility (the geometry term over 4 n·l n·v).
fn visibility_smith_ggx(n_dot_v: f32, n_dot_l: f32, alpha: f32) -> f32 {
    let a2 = alpha * alpha;
    let gv = n_dot_l * sqrt(n_dot_v * n_dot_v * (1.0 - a2) + a2);
    let gl = n_dot_v * sqrt(n_dot_l * n_dot_l * (1.0 - a2) + a2);
    return 0.5 / max(gv + gl, 1e-5);
}

fn fresnel_schlick(f0: vec3<f32>, v_dot_h: f32) -> vec3<f32> {
    return f0 + (vec3<f32>(1.0) - f0) * pow(1.0 - v_dot_h, 5.0);
}

// Karis' analytic fit of the split-sum environment BRDF.
fn environment_brdf(f0: vec3<f32>, roughness: f32, n_dot_v: f32) -> vec3<f32> {
    let c0 = vec4<f32>(-1.0, -0.0275, -0.572, 0.022);
    let c1 = vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let r = roughness * c0 + c1;
    let a004 = min(r.x * r.x, exp2(-9.28 * n_dot_v)) * r.x + r.y;
    let ab = vec2<f32>(-1.04, 1.04) * a004 + r.zw;
    return f0 * ab.x + ab.y;
}

struct Surface {
    normal: vec3<f32>,
    view: vec3<f32>,
    n_dot_v: f32,
    diffuse: vec3<f32>,
    f0: vec3<f32>,
    roughness: f32,
    alpha: f32,
};

// Light reflected towards the eye from light arriving along `l` with `radiance`.
fn shade(s: Surface, l: vec3<f32>, radiance: vec3<f32>) -> vec3<f32> {
    let n_dot_l = dot(s.normal, l);
    if n_dot_l <= 0.0 {
        return vec3<f32>(0.0);
    }
    let h = normalize(l + s.view);
    let n_dot_h = clamp(dot(s.normal, h), 0.0, 1.0);
    let v_dot_h = clamp(dot(s.view, h), 0.0, 1.0);
    let f = fresnel_schlick(s.f0, v_dot_h);
    let specular = distribution_ggx(n_dot_h, s.alpha) * visibility_smith_ggx(s.n_dot_v, n_dot_l, s.alpha) * f;
    let diffuse = (vec3<f32>(1.0) - f) * s.diffuse / PI;
    // × π, so intensity 1 lights a white matte surface to 1.
    return (diffuse + specular) * radiance * (n_dot_l * PI);
}

fn hemisphere(direction: vec3<f32>) -> vec3<f32> {
    return mix(lights.ground.rgb, lights.sky.rgb, direction.y * 0.5 + 0.5);
}

// Khronos PBR Neutral tone mapping.
fn tone_map(color: vec3<f32>) -> vec3<f32> {
    let start_compression = 0.8 - 0.04;
    let desaturation = 0.15;
    let x = min(color.r, min(color.g, color.b));
    let offset = select(0.04, x - 6.25 * x * x, x < 0.08);
    let c = color - offset;
    let peak = max(c.r, max(c.g, c.b));
    if peak < start_compression {
        return c;
    }
    let d = 1.0 - start_compression;
    let new_peak = 1.0 - d * d / (peak + d - start_compression);
    let g = 1.0 - 1.0 / (desaturation * (peak - new_peak) + 1.0);
    return mix(c * (new_peak / peak), vec3<f32>(new_peak), g);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    // Every texture is sampled up front, in uniform control flow.
    let base_sample = textureSample(base_color_texture, material_sampler, in.uv);
    let mr_sample = textureSample(metallic_roughness_texture, material_sampler, in.uv);
    let normal_sample = textureSample(normal_texture, material_sampler, in.uv).xyz;
    let occlusion_sample = textureSample(occlusion_texture, material_sampler, in.uv).r;
    let emissive_sample = textureSample(emissive_texture, material_sampler, in.uv).rgb;

    let albedo = material.base_color * base_sample;
    let metallic = clamp(material.params.x * mr_sample.b, 0.0, 1.0);
    let roughness = clamp(material.params.y * mr_sample.g, MIN_ROUGHNESS, 1.0);
    let occlusion = 1.0 + material.params.w * (occlusion_sample - 1.0);

    // Normal mapping in the tangent frame, re-orthogonalized after interpolation. Without a
    // usable tangent the interpolated normal is kept.
    let geometric = normalize(in.world_normal);
    let along = in.world_tangent.xyz - geometric * dot(geometric, in.world_tangent.xyz);
    let tangent_length = length(along);
    let tangent = along / max(tangent_length, 1e-6);
    let bitangent = cross(geometric, tangent) * in.world_tangent.w;
    let local = vec3<f32>((normal_sample.xy * 2.0 - 1.0) * material.params.z, normal_sample.z * 2.0 - 1.0);
    let mapped = normalize(mat3x3<f32>(tangent, bitangent, geometric) * local);
    let n = select(geometric, mapped, tangent_length > 1e-6 && dot(local, local) > 1e-8);

    let v = normalize(camera.position.xyz - in.world_position);
    var s: Surface;
    s.normal = n;
    s.view = v;
    // Normal maps can tilt a normal past the view; keep n·v positive.
    s.n_dot_v = max(dot(n, v), 1e-4);
    s.diffuse = albedo.rgb * (1.0 - metallic);
    s.f0 = mix(vec3<f32>(0.04), albedo.rgb, metallic);
    s.roughness = roughness;
    s.alpha = roughness * roughness;

    var color = vec3<f32>(0.0);
    for (var i = 0u; i < min(lights.counts.x, MAX_DIRECTIONAL_LIGHTS); i++) {
        let light = lights.directional[i];
        color += shade(s, light.to_light.xyz, light.radiance.rgb);
    }
    for (var i = 0u; i < min(lights.counts.y, MAX_POINT_LIGHTS); i++) {
        let light = lights.point[i];
        let offset = light.position_range.xyz - in.world_position;
        let distance_squared = max(dot(offset, offset), 1e-4);
        var falloff = 1.0 / distance_squared;
        let range = light.position_range.w;
        if range > 0.0 {
            // KHR_lights_punctual's window: fades to zero at the range.
            let ratio = distance_squared / (range * range);
            let window = clamp(1.0 - ratio * ratio, 0.0, 1.0);
            falloff *= window * window;
        }
        color += shade(s, offset * inverseSqrt(distance_squared), light.radiance.rgb * falloff);
    }

    // Ambient: diffuse from the hemisphere around the normal, specular from the reflection,
    // blurred towards the diffuse term as the surface gets rougher.
    let reflected = reflect(-v, n);
    let environment = mix(hemisphere(reflected), hemisphere(n), roughness);
    let ambient = s.diffuse * hemisphere(n) + environment * environment_brdf(s.f0, roughness, s.n_dot_v);
    color += ambient * occlusion;

    color += material.emissive.rgb * emissive_sample;
    return vec4<f32>(tone_map(color), albedo.a);
}
