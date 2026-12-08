/* Trimtab V1.4 — Moteur de rendu haute performance WebGPU / WebGL2 instancié + repli Canvas2D (0 CDN) */

const GLSL_NODE_VERT = `#version 300 es
precision highp float;
layout(location = 0) in vec2 a_quad;
layout(location = 1) in vec3 a_pos;
layout(location = 2) in vec4 a_color;
layout(location = 3) in float a_radius;
layout(location = 4) in float a_ring;

uniform vec2 u_viewport;
uniform float u_is3d;
uniform vec4 u_cam2d; // (cx, cy, zoom, nodeScale)
uniform vec4 u_cam3d_pos; // (cx, cy, cz, dist)
uniform vec4 u_cam3d_ang; // (yaw, pitch, fov, nodeScale)

out vec2 v_local;
out vec4 v_color;
out float v_ring;
out float v_depthFade;

void main() {
  v_local = a_quad;
  v_color = a_color;
  v_ring = a_ring;

  if (a_color.a <= 0.005 || a_radius <= 0.05) {
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    v_depthFade = 0.0;
    return;
  }

  float sx = 0.0;
  float sy = 0.0;
  float sr = a_radius;
  float zNdc = 0.0;
  v_depthFade = 1.0;

  if (u_is3d > 0.5) {
    float dx = a_pos.x - u_cam3d_pos.x;
    float dy = a_pos.y - u_cam3d_pos.y;
    float dz = a_pos.z - u_cam3d_pos.z;
    float cy = cos(u_cam3d_ang.x);
    float syaw = sin(u_cam3d_ang.x);
    float cp = cos(u_cam3d_ang.y);
    float sp = sin(u_cam3d_ang.y);

    float x1 = dx * cy - dz * syaw;
    float z1 = dx * syaw + dz * cy;
    float y2 = dy * cp - z1 * sp;
    float z2 = dy * sp + z1 * cp;

    float zCam = z2 + u_cam3d_pos.w;
    if (zCam < 20.0) {
      gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
      v_depthFade = 0.0;
      return;
    }
    float scale = u_cam3d_ang.z / zCam;
    sx = u_viewport.x * 0.5 + x1 * scale;
    sy = u_viewport.y * 0.5 + y2 * scale;
    sr = clamp(a_radius * u_cam3d_ang.w * pow(scale, 0.78), 1.6, 30.0);
    zNdc = clamp((zCam - 20.0) / 4200.0, 0.0, 0.99);
    v_depthFade = clamp(680.0 / zCam, 0.25, 1.0);
  } else {
    float z = u_cam2d.z;
    sx = (a_pos.x - u_cam2d.x) * z + u_viewport.x * 0.5;
    sy = (a_pos.y - u_cam2d.y) * z + u_viewport.y * 0.5;
    sr = clamp(a_radius * u_cam2d.w * pow(max(0.08, z), 0.65), 1.6, 28.0);
    zNdc = a_ring > 0.5 ? -0.1 : 0.0;
  }

  float quadR = sr + (a_ring > 0.5 ? 5.0 : 1.5);
  float px = sx + a_quad.x * quadR;
  float py = sy + a_quad.y * quadR;

  float ndcX = (px / u_viewport.x) * 2.0 - 1.0;
  float ndcY = 1.0 - (py / u_viewport.y) * 2.0;
  gl_Position = vec4(ndcX, ndcY, zNdc, 1.0);
}`;

const GLSL_NODE_FRAG = `#version 300 es
precision highp float;
in vec2 v_local;
in vec4 v_color;
in float v_ring;
in float v_depthFade;

uniform float u_is3d;
out vec4 outColor;

void main() {
  float d = length(v_local);
  if (d > 1.0) discard;

  float alpha = v_color.a * (u_is3d > 0.5 ? mix(0.45, 1.0, v_depthFade) : 1.0);
  vec3 col = v_color.rgb;

  if (v_ring > 0.5) {
    // Corps + anneau lumineux externe pour sélection / phare / onde
    if (d > 0.74) {
      float ringEdge = smoothstep(1.0, 0.88, d) * smoothstep(0.68, 0.80, d);
      vec3 ringCol = v_ring > 1.5 ? vec3(0.13, 0.83, 0.52) : vec3(1.0, 1.0, 1.0);
      outColor = vec4(ringCol, ringEdge * 0.95);
      return;
    }
    float bodyD = d / 0.74;
    if (u_is3d > 0.5) {
      float spec = clamp(1.0 - length(v_local / 0.74 + vec2(0.32, 0.32)), 0.0, 1.0);
      col = mix(col, vec3(1.0), spec * 0.45);
    }
    float aa = smoothstep(1.0, 0.85, bodyD);
    outColor = vec4(col, alpha * aa);
    return;
  }

  if (u_is3d > 0.5) {
    float shade = clamp(1.0 - length(v_local + vec2(0.32, 0.32)) * 0.8, 0.0, 1.0);
    col = mix(col * 0.58, mix(col, vec3(1.0), 0.55), shade);
  }
  float edge = smoothstep(1.0, 0.78, d);
  outColor = vec4(col, alpha * edge);
}`;

const GLSL_EDGE_VERT = `#version 300 es
precision highp float;
layout(location = 0) in vec3 a_pos;
layout(location = 1) in vec4 a_color;

uniform vec2 u_viewport;
uniform float u_is3d;
uniform float u_edgeAlphaScale;
uniform vec4 u_cam2d;
uniform vec4 u_cam3d_pos;
uniform vec4 u_cam3d_ang;

out vec4 v_color;

void main() {
  float effAlpha = a_color.a * u_edgeAlphaScale;
  v_color = vec4(a_color.rgb, effAlpha);
  if (effAlpha <= 0.002) {
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    return;
  }
  if (u_is3d > 0.5) {
    float dx = a_pos.x - u_cam3d_pos.x;
    float dy = a_pos.y - u_cam3d_pos.y;
    float dz = a_pos.z - u_cam3d_pos.z;
    float cy = cos(u_cam3d_ang.x);
    float syaw = sin(u_cam3d_ang.x);
    float cp = cos(u_cam3d_ang.y);
    float sp = sin(u_cam3d_ang.y);
    float x1 = dx * cy - dz * syaw;
    float z1 = dx * syaw + dz * cy;
    float y2 = dy * cp - z1 * sp;
    float z2 = dy * sp + z1 * cp;
    float zCam = z2 + u_cam3d_pos.w;
    // Projection homogène clip-space : clipping matériel exact sur le plan proche (zCam = 20)
    float fov = u_cam3d_ang.z;
    float nearP = 20.0;
    float farP = 6500.0;
    float clipX = x1 * (2.0 * fov / max(1.0, u_viewport.x));
    float clipY = -y2 * (2.0 * fov / max(1.0, u_viewport.y));
    float clipZ = ((farP + nearP) * zCam - 2.0 * farP * nearP) / (farP - nearP);
    v_color.a *= clamp(620.0 / max(nearP, zCam), 0.16, 1.0);
    gl_Position = vec4(clipX, clipY, clipZ, zCam);
    return;
  }
  float z = u_cam2d.z;
  float sx = (a_pos.x - u_cam2d.x) * z + u_viewport.x * 0.5;
  float sy = (a_pos.y - u_cam2d.y) * z + u_viewport.y * 0.5;
  float ndcX = (sx / u_viewport.x) * 2.0 - 1.0;
  float ndcY = 1.0 - (sy / u_viewport.y) * 2.0;
  gl_Position = vec4(ndcX, ndcY, 0.5, 1.0);
}`;

const GLSL_EDGE_FRAG = `#version 300 es
precision highp float;
in vec4 v_color;
out vec4 outColor;
void main() {
  if (v_color.a <= 0.002) discard;
  outColor = v_color;
}`;

const WGSL_SHADER = `
struct Uniforms {
  viewport: vec2<f32>,
  is3d: f32,
  edgeAlphaScale: f32,
  cam2d: vec4<f32>,
  cam3d_pos: vec4<f32>,
  cam3d_ang: vec4<f32>,
};

@group(0) @binding(0) var<uniform> uni: Uniforms;

struct NodeOut {
  @builtin(position) pos: vec4<f32>,
  @location(0) local: vec2<f32>,
  @location(1) color: vec4<f32>,
  @location(2) ring: f32,
  @location(3) depthFade: f32,
};

@vertex
fn vs_node(
  @location(0) quad: vec2<f32>,
  @location(1) worldPos: vec3<f32>,
  @location(2) color: vec4<f32>,
  @location(3) radius: f32,
  @location(4) ring: f32,
) -> NodeOut {
  var out: NodeOut;
  out.local = quad;
  out.color = color;
  out.ring = ring;
  out.depthFade = 1.0;

  if (color.a <= 0.005 || radius <= 0.05) {
    out.pos = vec4<f32>(2.0, 2.0, 2.0, 1.0);
    return out;
  }

  var sx: f32 = 0.0;
  var sy: f32 = 0.0;
  var sr: f32 = radius;
  var zNdc: f32 = 0.0;

  if (uni.is3d > 0.5) {
    let dx = worldPos.x - uni.cam3d_pos.x;
    let dy = worldPos.y - uni.cam3d_pos.y;
    let dz = worldPos.z - uni.cam3d_pos.z;
    let cy = cos(uni.cam3d_ang.x);
    let syaw = sin(uni.cam3d_ang.x);
    let cp = cos(uni.cam3d_ang.y);
    let sp = sin(uni.cam3d_ang.y);
    let x1 = dx * cy - dz * syaw;
    let z1 = dx * syaw + dz * cy;
    let y2 = dy * cp - z1 * sp;
    let z2 = dy * sp + z1 * cp;
    let zCam = z2 + uni.cam3d_pos.w;
    if (zCam < 20.0) {
      out.pos = vec4<f32>(2.0, 2.0, 2.0, 1.0);
      return out;
    }
    let sc = uni.cam3d_ang.z / zCam;
    sx = uni.viewport.x * 0.5 + x1 * sc;
    sy = uni.viewport.y * 0.5 + y2 * sc;
    sr = clamp(radius * uni.cam3d_ang.w * pow(sc, 0.78), 1.6, 30.0);
    zNdc = clamp((zCam - 20.0) / 4200.0, 0.0, 0.99);
    out.depthFade = clamp(680.0 / zCam, 0.25, 1.0);
  } else {
    let z = uni.cam2d.z;
    sx = (worldPos.x - uni.cam2d.x) * z + uni.viewport.x * 0.5;
    sy = (worldPos.y - uni.cam2d.y) * z + uni.viewport.y * 0.5;
    sr = clamp(radius * uni.cam2d.w * pow(max(0.08, z), 0.65), 1.6, 28.0);
    zNdc = select(0.1, 0.01, ring > 0.5);
  }

  let quadR = sr + select(1.5, 5.0, ring > 0.5);
  let px = sx + quad.x * quadR;
  let py = sy + quad.y * quadR;
  out.pos = vec4<f32>((px / uni.viewport.x) * 2.0 - 1.0, 1.0 - (py / uni.viewport.y) * 2.0, zNdc, 1.0);
  return out;
}

@fragment
fn fs_node(in: NodeOut) -> @location(0) vec4<f32> {
  let d = length(in.local);
  if (d > 1.0) { discard; }
  let alpha = in.color.a * select(1.0, mix(0.45, 1.0, in.depthFade), uni.is3d > 0.5);
  var col = in.color.rgb;
  if (in.ring > 0.5 && d > 0.74) {
    let re = smoothstep(1.0, 0.88, d) * smoothstep(0.68, 0.80, d);
    let rc = select(vec3<f32>(1.0, 1.0, 1.0), vec3<f32>(0.13, 0.83, 0.52), in.ring > 1.5);
    return vec4<f32>(rc, re * 0.95);
  }
  if (uni.is3d > 0.5) {
    let shade = clamp(1.0 - length(in.local + vec2<f32>(0.32, 0.32)) * 0.8, 0.0, 1.0);
    col = mix(col * 0.58, mix(col, vec3<f32>(1.0), 0.55), shade);
  }
  let edge = smoothstep(1.0, 0.78, d);
  return vec4<f32>(col, alpha * edge);
}

struct EdgeOut {
  @builtin(position) pos: vec4<f32>,
  @location(0) color: vec4<f32>,
};

@vertex
fn vs_edge(@location(0) worldPos: vec3<f32>, @location(1) color: vec4<f32>) -> EdgeOut {
  var out: EdgeOut;
  let effAlpha = color.a * uni.edgeAlphaScale;
  out.color = vec4<f32>(color.rgb, effAlpha);
  if (effAlpha <= 0.002) {
    out.pos = vec4<f32>(2.0, 2.0, 2.0, 1.0);
    return out;
  }
  if (uni.is3d > 0.5) {
    let dx = worldPos.x - uni.cam3d_pos.x;
    let dy = worldPos.y - uni.cam3d_pos.y;
    let dz = worldPos.z - uni.cam3d_pos.z;
    let cy = cos(uni.cam3d_ang.x);
    let syaw = sin(uni.cam3d_ang.x);
    let cp = cos(uni.cam3d_ang.y);
    let sp = sin(uni.cam3d_ang.y);
    let x1 = dx * cy - dz * syaw;
    let z1 = dx * syaw + dz * cy;
    let y2 = dy * cp - z1 * sp;
    let z2 = dy * sp + z1 * cp;
    let zCam = z2 + uni.cam3d_pos.w;
    let fov = uni.cam3d_ang.z;
    let nearP = 20.0;
    let farP = 6500.0;
    let clipX = x1 * (2.0 * fov / max(1.0, uni.viewport.x));
    let clipY = -y2 * (2.0 * fov / max(1.0, uni.viewport.y));
    let clipZ = (farP * (zCam - nearP)) / (farP - nearP);
    out.color.a = out.color.a * clamp(620.0 / max(nearP, zCam), 0.16, 1.0);
    out.pos = vec4<f32>(clipX, clipY, clipZ, zCam);
    return out;
  }
  let z = uni.cam2d.z;
  let sx = (worldPos.x - uni.cam2d.x) * z + uni.viewport.x * 0.5;
  let sy = (worldPos.y - uni.cam2d.y) * z + uni.viewport.y * 0.5;
  out.pos = vec4<f32>((sx / uni.viewport.x) * 2.0 - 1.0, 1.0 - (sy / uni.viewport.y) * 2.0, 0.5, 1.0);
  return out;
}

@fragment
fn fs_edge(in: EdgeOut) -> @location(0) vec4<f32> {
  if (in.color.a <= 0.002) { discard; }
  return in.color;
}
`;

function compileShader(gl, type, src) {
  const sh = gl.createShader(type);
  gl.shaderSource(sh, src);
  gl.compileShader(sh);
  if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) {
    const info = gl.getShaderInfoLog(sh);
    gl.deleteShader(sh);
    throw new Error(`GLSL compile error: ${info}`);
  }
  return sh;
}

function linkProgram(gl, vsSrc, fsSrc) {
  const vs = compileShader(gl, gl.VERTEX_SHADER, vsSrc);
  const fs = compileShader(gl, gl.FRAGMENT_SHADER, fsSrc);
  const prog = gl.createProgram();
  gl.attachShader(prog, vs);
  gl.attachShader(prog, fs);
  gl.linkProgram(prog);
  gl.deleteShader(vs);
  gl.deleteShader(fs);
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) {
    const info = gl.getProgramInfoLog(prog);
    gl.deleteProgram(prog);
    throw new Error(`GLSL link error: ${info}`);
  }
  return prog;
}

/** Moteur unifié : tente WebGL2 synchrone (ou WebGPU asynchrone si dispo), avec repli transparent Canvas2D. */
export class UnifiedVizRenderer {
  constructor(canvas, opts = {}) {
    this.canvas = canvas;
    this.backend = "canvas2d";
    this.width = 800;
    this.height = 500;
    this.dpr = 1;

    this.nodeCount = 0;
    this.edgeVertexCount = 0;
    this.focusEdgeVertexCount = 0;

    // Buffers CPU conservés pour hit-test spatial & repli Canvas2D
    this.posArr = new Float32Array(0);
    this.colArr = new Float32Array(0);
    this.radArr = new Float32Array(0);
    this.ringArr = new Float32Array(0);
    this.edgePosArr = new Float32Array(0);
    this.edgeColArr = new Float32Array(0);
    this.focusEdgePosArr = new Float32Array(0);
    this.focusEdgeColArr = new Float32Array(0);

    this.gl = null;
    this.ctx2d = null;
    this.gpu = null;

    this.initBestSyncBackend();
    if (opts.tryWebGpu && typeof navigator !== "undefined" && navigator.gpu) {
      this.tryUpgradeWebGpu().catch(() => {});
    }
  }

  initBestSyncBackend() {
    if (!this.canvas) return;
    try {
      const gl = this.canvas.getContext("webgl2", {
        antialias: true,
        alpha: false,
        preserveDrawingBuffer: false,
        powerPreference: "high-performance",
      });
      if (gl) {
        this.setupWebGl2(gl);
        this.gl = gl;
        this.backend = "webgl2";
        return;
      }
    } catch {
      /* repli Canvas2D */
    }
    this.ctx2d = this.canvas.getContext("2d");
    this.backend = "canvas2d";
  }

  setupWebGl2(gl) {
    this.glNodeProg = linkProgram(gl, GLSL_NODE_VERT, GLSL_NODE_FRAG);
    this.glEdgeProg = linkProgram(gl, GLSL_EDGE_VERT, GLSL_EDGE_FRAG);

    this.nodeUni = {
      viewport: gl.getUniformLocation(this.glNodeProg, "u_viewport"),
      is3d: gl.getUniformLocation(this.glNodeProg, "u_is3d"),
      cam2d: gl.getUniformLocation(this.glNodeProg, "u_cam2d"),
      cam3dPos: gl.getUniformLocation(this.glNodeProg, "u_cam3d_pos"),
      cam3dAng: gl.getUniformLocation(this.glNodeProg, "u_cam3d_ang"),
    };
    this.edgeUni = {
      viewport: gl.getUniformLocation(this.glEdgeProg, "u_viewport"),
      is3d: gl.getUniformLocation(this.glEdgeProg, "u_is3d"),
      edgeAlphaScale: gl.getUniformLocation(this.glEdgeProg, "u_edgeAlphaScale"),
      cam2d: gl.getUniformLocation(this.glEdgeProg, "u_cam2d"),
      cam3dPos: gl.getUniformLocation(this.glEdgeProg, "u_cam3d_pos"),
      cam3dAng: gl.getUniformLocation(this.glEdgeProg, "u_cam3d_ang"),
    };

    const quad = new Float32Array([-1, -1, 1, -1, -1, 1, -1, 1, 1, -1, 1, 1]);
    this.glQuadBuf = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, this.glQuadBuf);
    gl.bufferData(gl.ARRAY_BUFFER, quad, gl.STATIC_DRAW);

    this.glPosBuf = gl.createBuffer();
    this.glColBuf = gl.createBuffer();
    this.glRadBuf = gl.createBuffer();
    this.glRingBuf = gl.createBuffer();

    this.glNodeVao = gl.createVertexArray();
    gl.bindVertexArray(this.glNodeVao);

    gl.bindBuffer(gl.ARRAY_BUFFER, this.glQuadBuf);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);

    gl.bindBuffer(gl.ARRAY_BUFFER, this.glPosBuf);
    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 3, gl.FLOAT, false, 0, 0);
    gl.vertexAttribDivisor(1, 1);

    gl.bindBuffer(gl.ARRAY_BUFFER, this.glColBuf);
    gl.enableVertexAttribArray(2);
    gl.vertexAttribPointer(2, 4, gl.FLOAT, false, 0, 0);
    gl.vertexAttribDivisor(2, 1);

    gl.bindBuffer(gl.ARRAY_BUFFER, this.glRadBuf);
    gl.enableVertexAttribArray(3);
    gl.vertexAttribPointer(3, 1, gl.FLOAT, false, 0, 0);
    gl.vertexAttribDivisor(3, 1);

    gl.bindBuffer(gl.ARRAY_BUFFER, this.glRingBuf);
    gl.enableVertexAttribArray(4);
    gl.vertexAttribPointer(4, 1, gl.FLOAT, false, 0, 0);
    gl.vertexAttribDivisor(4, 1);

    this.glEdgePosBuf = gl.createBuffer();
    this.glEdgeColBuf = gl.createBuffer();
    this.glEdgeVao = gl.createVertexArray();
    gl.bindVertexArray(this.glEdgeVao);

    gl.bindBuffer(gl.ARRAY_BUFFER, this.glEdgePosBuf);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 0, 0);

    gl.bindBuffer(gl.ARRAY_BUFFER, this.glEdgeColBuf);
    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 4, gl.FLOAT, false, 0, 0);

    this.glFocusEdgePosBuf = gl.createBuffer();
    this.glFocusEdgeColBuf = gl.createBuffer();
    this.glFocusEdgeVao = gl.createVertexArray();
    gl.bindVertexArray(this.glFocusEdgeVao);

    gl.bindBuffer(gl.ARRAY_BUFFER, this.glFocusEdgePosBuf);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 0, 0);

    gl.bindBuffer(gl.ARRAY_BUFFER, this.glFocusEdgeColBuf);
    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 4, gl.FLOAT, false, 0, 0);

    gl.bindVertexArray(null);
  }

  async tryUpgradeWebGpu() {
    if (!navigator.gpu || !this.canvas || !this.canvas.parentElement) return;
    const adapter = await navigator.gpu.requestAdapter();
    if (!adapter) return;
    const device = await adapter.requestDevice();
    if (!device) return;

    // Crée un nouveau canvas WebGPU pour ne pas entrer en conflit avec le contexte WebGL2 existant
    const gpuCanvas = document.createElement("canvas");
    gpuCanvas.className = this.canvas.className;
    gpuCanvas.id = this.canvas.id;
    gpuCanvas.setAttribute("aria-label", this.canvas.getAttribute("aria-label") || "");
    gpuCanvas.style.cssText = this.canvas.style.cssText;

    const ctx = gpuCanvas.getContext("webgpu");
    if (!ctx) return;

    const format = navigator.gpu.getPreferredCanvasFormat();
    ctx.configure({ device, format, alphaMode: "opaque" });

    const shaderModule = device.createShaderModule({ code: WGSL_SHADER });
    const uniformBuf = device.createBuffer({
      size: 64,
      usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST,
    });
    const focusUniformBuf = device.createBuffer({
      size: 64,
      usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST,
    });
    const bindLayout = device.createBindGroupLayout({
      entries: [{ binding: 0, visibility: GPUShaderStage.VERTEX | GPUShaderStage.FRAGMENT, buffer: { type: "uniform" } }],
    });
    const bindGroup = device.createBindGroup({
      layout: bindLayout,
      entries: [{ binding: 0, resource: { buffer: uniformBuf } }],
    });
    const focusBindGroup = device.createBindGroup({
      layout: bindLayout,
      entries: [{ binding: 0, resource: { buffer: focusUniformBuf } }],
    });
    const pipelineLayout = device.createPipelineLayout({ bindGroupLayouts: [bindLayout] });

    const blend = {
      color: { srcFactor: "src-alpha", dstFactor: "one-minus-src-alpha", operation: "add" },
      alpha: { srcFactor: "one", dstFactor: "one-minus-src-alpha", operation: "add" },
    };

    const nodePipeline = device.createRenderPipeline({
      layout: pipelineLayout,
      vertex: {
        module: shaderModule,
        entryPoint: "vs_node",
        buffers: [
          { arrayStride: 8, stepMode: "vertex", attributes: [{ shaderLocation: 0, offset: 0, format: "float32x2" }] },
          { arrayStride: 12, stepMode: "instance", attributes: [{ shaderLocation: 1, offset: 0, format: "float32x3" }] },
          { arrayStride: 16, stepMode: "instance", attributes: [{ shaderLocation: 2, offset: 0, format: "float32x4" }] },
          { arrayStride: 4, stepMode: "instance", attributes: [{ shaderLocation: 3, offset: 0, format: "float32" }] },
          { arrayStride: 4, stepMode: "instance", attributes: [{ shaderLocation: 4, offset: 0, format: "float32" }] },
        ],
      },
      fragment: { module: shaderModule, entryPoint: "fs_node", targets: [{ format, blend }] },
      primitive: { topology: "triangle-list" },
    });

    const edgePipeline = device.createRenderPipeline({
      layout: pipelineLayout,
      vertex: {
        module: shaderModule,
        entryPoint: "vs_edge",
        buffers: [
          { arrayStride: 12, stepMode: "vertex", attributes: [{ shaderLocation: 0, offset: 0, format: "float32x3" }] },
          { arrayStride: 16, stepMode: "vertex", attributes: [{ shaderLocation: 1, offset: 0, format: "float32x4" }] },
        ],
      },
      fragment: { module: shaderModule, entryPoint: "fs_edge", targets: [{ format, blend }] },
      primitive: { topology: "line-list" },
    });

    const quadData = new Float32Array([-1, -1, 1, -1, -1, 1, -1, 1, 1, -1, 1, 1]);
    const quadBuf = device.createBuffer({
      size: quadData.byteLength,
      usage: GPUBufferUsage.VERTEX | GPUBufferUsage.COPY_DST,
    });
    device.queue.writeBuffer(quadBuf, 0, quadData);

    gpuCanvas.width = this.canvas.width;
    gpuCanvas.height = this.canvas.height;
    this.canvas.replaceWith(gpuCanvas);
    this.canvas = gpuCanvas;
    this.gl = null;
    this.ctx2d = null;
    this.gpu = {
      device,
      ctx,
      format,
      uniformBuf,
      focusUniformBuf,
      bindGroup,
      focusBindGroup,
      nodePipeline,
      edgePipeline,
      quadBuf,
      posBuf: null,
      colBuf: null,
      radBuf: null,
      ringBuf: null,
      edgePosBuf: null,
      edgeColBuf: null,
      focusEdgePosBuf: null,
      focusEdgeColBuf: null,
    };
    this.backend = "webgpu";

    if (this.nodeCount > 0) {
      this.uploadNodesGpu();
    }
    if (this.edgeVertexCount > 0) {
      this.uploadEdgesGpu();
    }
    if (this.focusEdgeVertexCount > 0) {
      this.uploadFocusEdgesGpu();
    }
  }

  resize(w, h, dpr) {
    this.width = w;
    this.height = h;
    this.dpr = dpr;
    if (!this.canvas) return;
    const pw = Math.max(1, Math.floor(w * dpr));
    const ph = Math.max(1, Math.floor(h * dpr));
    if (this.canvas.width !== pw || this.canvas.height !== ph) {
      this.canvas.width = pw;
      this.canvas.height = ph;
      this.canvas.style.width = `${w}px`;
      this.canvas.style.height = `${h}px`;
    }
  }

  setNodes(count, posXYZ, colorRGBA, radii, ringFlags) {
    this.nodeCount = count;
    this.posArr = posXYZ;
    this.colArr = colorRGBA;
    this.radArr = radii;
    this.ringArr = ringFlags;

    if (this.backend === "webgl2" && this.gl) {
      const gl = this.gl;
      gl.bindBuffer(gl.ARRAY_BUFFER, this.glPosBuf);
      gl.bufferData(gl.ARRAY_BUFFER, posXYZ, gl.DYNAMIC_DRAW);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.glColBuf);
      gl.bufferData(gl.ARRAY_BUFFER, colorRGBA, gl.DYNAMIC_DRAW);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.glRadBuf);
      gl.bufferData(gl.ARRAY_BUFFER, radii, gl.DYNAMIC_DRAW);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.glRingBuf);
      gl.bufferData(gl.ARRAY_BUFFER, ringFlags, gl.DYNAMIC_DRAW);
    } else if (this.backend === "webgpu" && this.gpu) {
      this.uploadNodesGpu();
    }
  }

  updatePositions(posXYZ) {
    this.posArr = posXYZ;
    if (this.backend === "webgl2" && this.gl) {
      const gl = this.gl;
      gl.bindBuffer(gl.ARRAY_BUFFER, this.glPosBuf);
      gl.bufferData(gl.ARRAY_BUFFER, posXYZ, gl.DYNAMIC_DRAW);
    } else if (this.backend === "webgpu" && this.gpu && this.gpu.posBuf) {
      this.gpu.device.queue.writeBuffer(this.gpu.posBuf, 0, posXYZ);
    }
  }

  /** Met à jour uniquement les attributs visuels (couleur, rayon, anneau) sans ré-uploader les positions. */
  updateNodeVisuals(colorRGBA, radii, ringFlags) {
    this.colArr = colorRGBA;
    this.radArr = radii;
    this.ringArr = ringFlags;
    if (this.backend === "webgl2" && this.gl) {
      const gl = this.gl;
      gl.bindBuffer(gl.ARRAY_BUFFER, this.glColBuf);
      gl.bufferData(gl.ARRAY_BUFFER, colorRGBA, gl.DYNAMIC_DRAW);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.glRadBuf);
      gl.bufferData(gl.ARRAY_BUFFER, radii, gl.DYNAMIC_DRAW);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.glRingBuf);
      gl.bufferData(gl.ARRAY_BUFFER, ringFlags, gl.DYNAMIC_DRAW);
    } else if (this.backend === "webgpu" && this.gpu) {
      if (this.gpu.colBuf && this.gpu.colBuf.size >= colorRGBA.byteLength) {
        this.gpu.device.queue.writeBuffer(this.gpu.colBuf, 0, colorRGBA);
        this.gpu.device.queue.writeBuffer(this.gpu.radBuf, 0, radii);
        this.gpu.device.queue.writeBuffer(this.gpu.ringBuf, 0, ringFlags);
      } else {
        this.uploadNodesGpu();
      }
    }
  }

  setEdges(vertexCount, edgePosXYZ, edgeColorRGBA) {
    this.edgeVertexCount = vertexCount;
    this.edgePosArr = edgePosXYZ;
    this.edgeColArr = edgeColorRGBA;

    if (this.backend === "webgl2" && this.gl) {
      const gl = this.gl;
      gl.bindBuffer(gl.ARRAY_BUFFER, this.glEdgePosBuf);
      gl.bufferData(gl.ARRAY_BUFFER, edgePosXYZ, gl.DYNAMIC_DRAW);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.glEdgeColBuf);
      gl.bufferData(gl.ARRAY_BUFFER, edgeColorRGBA, gl.DYNAMIC_DRAW);
    } else if (this.backend === "webgpu" && this.gpu) {
      this.uploadEdgesGpu();
    }
  }

  /** Passe dédiée aux arêtes focalisées (survol, sélection, onde d'impact) — O(degré) sans toucher au fond. */
  setFocusEdges(vertexCount, edgePosXYZ, edgeColorRGBA) {
    this.focusEdgeVertexCount = vertexCount;
    this.focusEdgePosArr = edgePosXYZ;
    this.focusEdgeColArr = edgeColorRGBA;

    if (this.backend === "webgl2" && this.gl) {
      const gl = this.gl;
      gl.bindBuffer(gl.ARRAY_BUFFER, this.glFocusEdgePosBuf);
      gl.bufferData(gl.ARRAY_BUFFER, edgePosXYZ, gl.DYNAMIC_DRAW);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.glFocusEdgeColBuf);
      gl.bufferData(gl.ARRAY_BUFFER, edgeColorRGBA, gl.DYNAMIC_DRAW);
    } else if (this.backend === "webgpu" && this.gpu) {
      this.uploadFocusEdgesGpu();
    }
  }

  uploadNodesGpu() {
    const g = this.gpu;
    if (!g || this.nodeCount === 0) return;
    const mk = (arr, old) => {
      if (old && old.size >= arr.byteLength) {
        g.device.queue.writeBuffer(old, 0, arr);
        return old;
      }
      if (old) old.destroy();
      const b = g.device.createBuffer({
        size: Math.max(16, arr.byteLength),
        usage: GPUBufferUsage.VERTEX | GPUBufferUsage.COPY_DST,
      });
      g.device.queue.writeBuffer(b, 0, arr);
      return b;
    };
    g.posBuf = mk(this.posArr, g.posBuf);
    g.colBuf = mk(this.colArr, g.colBuf);
    g.radBuf = mk(this.radArr, g.radBuf);
    g.ringBuf = mk(this.ringArr, g.ringBuf);
  }

  uploadEdgesGpu() {
    const g = this.gpu;
    if (!g || this.edgeVertexCount === 0) return;
    const mk = (arr, old) => {
      if (old && old.size >= arr.byteLength) {
        g.device.queue.writeBuffer(old, 0, arr);
        return old;
      }
      if (old) old.destroy();
      const b = g.device.createBuffer({
        size: Math.max(16, arr.byteLength),
        usage: GPUBufferUsage.VERTEX | GPUBufferUsage.COPY_DST,
      });
      g.device.queue.writeBuffer(b, 0, arr);
      return b;
    };
    g.edgePosBuf = mk(this.edgePosArr, g.edgePosBuf);
    g.edgeColBuf = mk(this.edgeColArr, g.edgeColBuf);
  }

  uploadFocusEdgesGpu() {
    const g = this.gpu;
    if (!g || this.focusEdgeVertexCount === 0) return;
    const mk = (arr, old) => {
      if (old && old.size >= arr.byteLength) {
        g.device.queue.writeBuffer(old, 0, arr);
        return old;
      }
      if (old) old.destroy();
      const b = g.device.createBuffer({
        size: Math.max(16, arr.byteLength),
        usage: GPUBufferUsage.VERTEX | GPUBufferUsage.COPY_DST,
      });
      g.device.queue.writeBuffer(b, 0, arr);
      return b;
    };
    g.focusEdgePosBuf = mk(this.focusEdgePosArr, g.focusEdgePosBuf);
    g.focusEdgeColBuf = mk(this.focusEdgeColArr, g.focusEdgeColBuf);
  }

  render(state) {
    if (this.backend === "webgpu" && this.gpu) {
      this.renderWebGpu(state);
    } else if (this.backend === "webgl2" && this.gl) {
      this.renderWebGl2(state);
    } else if (this.ctx2d) {
      this.renderCanvas2d(state);
    }
  }

  renderWebGl2(st) {
    const gl = this.gl;
    const pw = this.canvas.width;
    const ph = this.canvas.height;
    gl.viewport(0, 0, pw, ph);
    const bg = st.bgRgb || [0.031, 0.047, 0.075];
    gl.clearColor(bg[0], bg[1], bg[2], 1.0);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);

    gl.enable(gl.BLEND);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);

    const is3dVal = st.is3d ? 1.0 : 0.0;
    const c2 = st.cam2d;
    const c3 = st.cam3d;
    const fov = Math.min(this.width, this.height) * 0.95;
    const baseEdgeAlphaScale = st.baseEdgeAlphaScale ?? 1.0;

    if ((this.edgeVertexCount >= 2 && baseEdgeAlphaScale > 0.004) || this.focusEdgeVertexCount >= 2) {
      gl.disable(gl.DEPTH_TEST);
      gl.useProgram(this.glEdgeProg);
      gl.uniform2f(this.edgeUni.viewport, this.width, this.height);
      gl.uniform1f(this.edgeUni.is3d, is3dVal);
      gl.uniform4f(this.edgeUni.cam2d, c2.x, c2.y, c2.zoom, st.nodeScale || 1.0);
      gl.uniform4f(this.edgeUni.cam3dPos, c3.cx, c3.cy, c3.cz, c3.dist);
      gl.uniform4f(this.edgeUni.cam3dAng, c3.yaw, c3.pitch, fov, st.nodeScale || 1.0);

      if (this.edgeVertexCount >= 2 && baseEdgeAlphaScale > 0.004) {
        gl.uniform1f(this.edgeUni.edgeAlphaScale, baseEdgeAlphaScale);
        gl.bindVertexArray(this.glEdgeVao);
        gl.drawArrays(gl.LINES, 0, this.edgeVertexCount);
      }
      if (this.focusEdgeVertexCount >= 2) {
        gl.uniform1f(this.edgeUni.edgeAlphaScale, 1.0);
        gl.bindVertexArray(this.glFocusEdgeVao);
        gl.drawArrays(gl.LINES, 0, this.focusEdgeVertexCount);
      }
    }

    if (this.nodeCount > 0) {
      gl.disable(gl.DEPTH_TEST);
      gl.useProgram(this.glNodeProg);
      gl.uniform2f(this.nodeUni.viewport, this.width, this.height);
      gl.uniform1f(this.nodeUni.is3d, is3dVal);
      gl.uniform4f(this.nodeUni.cam2d, c2.x, c2.y, c2.zoom, st.nodeScale || 1.0);
      gl.uniform4f(this.nodeUni.cam3dPos, c3.cx, c3.cy, c3.cz, c3.dist);
      gl.uniform4f(this.nodeUni.cam3dAng, c3.yaw, c3.pitch, fov, st.nodeScale || 1.0);
      gl.bindVertexArray(this.glNodeVao);
      gl.drawArraysInstanced(gl.TRIANGLES, 0, 6, this.nodeCount);
    }

    gl.bindVertexArray(null);
  }

  renderWebGpu(st) {
    const g = this.gpu;
    const c2 = st.cam2d;
    const c3 = st.cam3d;
    const fov = Math.min(this.width, this.height) * 0.95;

    const baseEdgeAlphaScale = st.baseEdgeAlphaScale ?? 1.0;
    const uniData = new Float32Array([
      this.width, this.height, st.is3d ? 1.0 : 0.0, baseEdgeAlphaScale,
      c2.x, c2.y, c2.zoom, st.nodeScale || 1.0,
      c3.cx, c3.cy, c3.cz, c3.dist,
      c3.yaw, c3.pitch, fov, st.nodeScale || 1.0,
    ]);
    g.device.queue.writeBuffer(g.uniformBuf, 0, uniData);

    if (this.focusEdgeVertexCount >= 2) {
      const focusUniData = new Float32Array(uniData);
      focusUniData[3] = 1.0;
      g.device.queue.writeBuffer(g.focusUniformBuf, 0, focusUniData);
    }

    const bg = st.bgRgb || [0.031, 0.047, 0.075];
    const encoder = g.device.createCommandEncoder();
    const view = g.ctx.getCurrentTexture().createView();
    const pass = encoder.beginRenderPass({
      colorAttachments: [
        {
          view,
          clearValue: { r: bg[0], g: bg[1], b: bg[2], a: 1.0 },
          loadOp: "clear",
          storeOp: "store",
        },
      ],
    });

    if (this.edgeVertexCount >= 2 && baseEdgeAlphaScale > 0.004 && g.edgePosBuf && g.edgeColBuf) {
      pass.setPipeline(g.edgePipeline);
      pass.setBindGroup(0, g.bindGroup);
      pass.setVertexBuffer(0, g.edgePosBuf);
      pass.setVertexBuffer(1, g.edgeColBuf);
      pass.draw(this.edgeVertexCount);
    }

    if (this.focusEdgeVertexCount >= 2 && g.focusEdgePosBuf && g.focusEdgeColBuf) {
      pass.setPipeline(g.edgePipeline);
      pass.setBindGroup(0, g.focusBindGroup);
      pass.setVertexBuffer(0, g.focusEdgePosBuf);
      pass.setVertexBuffer(1, g.focusEdgeColBuf);
      pass.draw(this.focusEdgeVertexCount);
    }

    if (this.nodeCount > 0 && g.posBuf && g.colBuf && g.radBuf && g.ringBuf) {
      pass.setPipeline(g.nodePipeline);
      pass.setBindGroup(0, g.bindGroup);
      pass.setVertexBuffer(0, g.quadBuf);
      pass.setVertexBuffer(1, g.posBuf);
      pass.setVertexBuffer(2, g.colBuf);
      pass.setVertexBuffer(3, g.radBuf);
      pass.setVertexBuffer(4, g.ringBuf);
      pass.draw(6, this.nodeCount);
    }

    pass.end();
    g.device.queue.submit([encoder.finish()]);
  }

  renderCanvas2d(st) {
    const ctx = this.ctx2d;
    const w = this.width;
    const h = this.height;
    ctx.save();
    ctx.scale(this.dpr, this.dpr);
    ctx.fillStyle = st.bgHex || "#080c13";
    ctx.fillRect(0, 0, w, h);

    const is3d = Boolean(st.is3d);
    const c2 = st.cam2d;
    const c3 = st.cam3d;
    const fov = Math.min(w, h) * 0.95;
    const cy = Math.cos(c3.yaw), sy = Math.sin(c3.yaw);
    const cp = Math.cos(c3.pitch), sp = Math.sin(c3.pitch);
    const scaleMul = st.nodeScale || 1.0;

    const proj = (x, y, z) => {
      if (!is3d) {
        return [(x - c2.x) * c2.zoom + w * 0.5, (y - c2.y) * c2.zoom + h * 0.5, c2.zoom];
      }
      const dx = x - c3.cx, dy = y - c3.cy, dz = z - c3.cz;
      const x1 = dx * cy - dz * sy;
      const z1 = dx * sy + dz * cy;
      const y2 = dy * cp - z1 * sp;
      const z2 = dy * sp + z1 * cp;
      const zCam = z2 + c3.dist;
      if (zCam < 20) return null;
      const s = fov / zCam;
      return [w * 0.5 + x1 * s, h * 0.5 + y2 * s, s];
    };

    // Arêtes (fond + focalisées avec clipping plan proche 3D)
    const drawEdgePass = (vCount, posA, colA, alphaScale, maxVerts, lineW) => {
      if (vCount < 2 || alphaScale <= 0.004) return;
      ctx.lineWidth = lineW;
      const limit = Math.min(vCount, maxVerts);
      for (let i = 0; i < limit; i += 2) {
        const a = colA[i * 4 + 3] * alphaScale;
        if (a <= 0.008) continue;
        const p0 = proj(posA[i * 3], posA[i * 3 + 1], posA[i * 3 + 2]);
        const p1 = proj(posA[(i + 1) * 3], posA[(i + 1) * 3 + 1], posA[(i + 1) * 3 + 2]);
        if (!p0 || !p1) continue;
        if ((p0[0] < -20 && p1[0] < -20) || (p0[0] > w + 20 && p1[0] > w + 20)) continue;
        const r = Math.round(colA[i * 4] * 255);
        const g = Math.round(colA[i * 4 + 1] * 255);
        const b = Math.round(colA[i * 4 + 2] * 255);
        ctx.strokeStyle = `rgba(${r},${g},${b},${Math.min(1, a).toFixed(3)})`;
        ctx.beginPath();
        ctx.moveTo(p0[0], p0[1]);
        ctx.lineTo(p1[0], p1[1]);
        ctx.stroke();
      }
    };
    drawEdgePass(this.edgeVertexCount, this.edgePosArr, this.edgeColArr, st.baseEdgeAlphaScale ?? 1.0, 24000, 1);
    drawEdgePass(this.focusEdgeVertexCount, this.focusEdgePosArr, this.focusEdgeColArr, 1.0, 4000, 1.35);

    // Nœuds
    for (let i = 0; i < this.nodeCount; i++) {
      const a = this.colArr[i * 4 + 3];
      if (a <= 0.01) continue;
      const p = proj(this.posArr[i * 3], this.posArr[i * 3 + 1], this.posArr[i * 3 + 2]);
      if (!p) continue;
      if (p[0] < -20 || p[0] > w + 20 || p[1] < -20 || p[1] > h + 20) continue;
      const r = Math.max(1.5, Math.min(26, this.radArr[i] * scaleMul * Math.pow(Math.max(0.08, p[2]), is3d ? 0.78 : 0.65)));
      const cr = Math.round(this.colArr[i * 4] * 255);
      const cg = Math.round(this.colArr[i * 4 + 1] * 255);
      const cb = Math.round(this.colArr[i * 4 + 2] * 255);
      ctx.fillStyle = `rgba(${cr},${cg},${cb},${a.toFixed(2)})`;
      ctx.beginPath();
      ctx.arc(p[0], p[1], r, 0, Math.PI * 2);
      ctx.fill();
      if (this.ringArr[i] > 0.5) {
        ctx.strokeStyle = this.ringArr[i] > 1.5 ? "#22c55e" : "#ffffff";
        ctx.lineWidth = 1.8;
        ctx.stroke();
      }
    }

    ctx.restore();
  }

  /** Hit-test O(N) ultra-rapide directement sur les TypedArrays (sans allocation par frame). */
  hitTest(mx, my, st) {
    if (this.nodeCount === 0) return -1;
    const is3d = Boolean(st.is3d);
    const c2 = st.cam2d;
    const c3 = st.cam3d;
    const w = this.width;
    const h = this.height;
    const fov = Math.min(w, h) * 0.95;
    const cy = Math.cos(c3.yaw), sy = Math.sin(c3.yaw);
    const cp = Math.cos(c3.pitch), sp = Math.sin(c3.pitch);
    const scaleMul = st.nodeScale || 1.0;

    let bestIdx = -1;
    let bestDepth = Infinity;

    for (let i = 0; i < this.nodeCount; i++) {
      if (this.colArr[i * 4 + 3] <= 0.02) continue;
      const wx = this.posArr[i * 3];
      const wy = this.posArr[i * 3 + 1];
      const wz = this.posArr[i * 3 + 2];

      let sx, syScreen, sr, depth = 0;
      if (is3d) {
        const dx = wx - c3.cx, dy = wy - c3.cy, dz = wz - c3.cz;
        const x1 = dx * cy - dz * sy;
        const z1 = dx * sy + dz * cy;
        const y2 = dy * cp - z1 * sp;
        const z2 = dy * sp + z1 * cp;
        const zCam = z2 + c3.dist;
        if (zCam < 20) continue;
        const s = fov / zCam;
        sx = w * 0.5 + x1 * s;
        syScreen = h * 0.5 + y2 * s;
        sr = Math.max(2, Math.min(28, this.radArr[i] * scaleMul * Math.pow(s, 0.78)));
        depth = zCam;
      } else {
        sx = (wx - c2.x) * c2.zoom + w * 0.5;
        syScreen = (wy - c2.y) * c2.zoom + h * 0.5;
        sr = Math.max(2, Math.min(28, this.radArr[i] * scaleMul * Math.pow(Math.max(0.08, c2.zoom), 0.65)));
      }

      const dx = mx - sx;
      const dy = my - syScreen;
      const hitR = Math.max(sr + 5, 9);
      if (dx * dx + dy * dy <= hitR * hitR) {
        if (!is3d || depth < bestDepth) {
          bestDepth = depth;
          bestIdx = i;
        }
      }
    }
    return bestIdx;
  }
}

if (typeof window !== "undefined") {
  window.TrimtabRenderEngine = { UnifiedVizRenderer };
}
