// 山脊主题（D）的着色器：从样稿 桂林山水-效果图/ridge2.html 里原样搬来 ridge 模式（uMode > 5.5 那一段），其他风格的代码不要。
// 立体 = 一条条横切的山脊线，光顺着线往右流；平面 = 一圈圈等高线，光绕着山转；uFlatF 在两者之间淡变。
// 和样稿的区别只有：湖的位置（uLake）、远处淡出的圆心和半径（uCenter / uFade）从常数改成 uniform，跟着真实数据走；
// uFlow = 0 时关掉流光（系统设置了「减少动态效果」）。

export const RIDGE_VERTEX = /* glsl */ `
  attribute float clr; attribute float wat; attribute vec2 pc;
  uniform float uFlat; uniform float uGrow;
  varying vec2 vPc; varying float vWat; varying vec3 vN0;
  varying float vClr; varying float vH; varying vec3 vW;
  void main(){
    vPc = pc; vWat = wat; vClr = clr; vN0 = normalize(normal); vH = position.y;
    vec4 w = modelMatrix * vec4(position.x, position.y * (1. - uFlat * .985) * uGrow, position.z, 1.);
    vW = w.xyz;
    gl_Position = projectionMatrix * viewMatrix * w;
  }`;

export const RIDGE_FRAGMENT = /* glsl */ `
  uniform float uFlatF; uniform float uTime; uniform vec3 uHov; uniform float uHovA; uniform float uFlow;
  uniform vec2 uLake; uniform vec2 uCenter; uniform vec2 uFade;
  varying vec2 vPc; varying float vWat; varying vec3 vN0;
  varying float vClr; varying float vH; varying vec3 vW;
  vec3 hx(int r, int g, int b){ return vec3(float(r), float(g), float(b)) / 255.; }
  float h21(vec2 p){ return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453); }
  void main(){
    vec3 bg = hx(18,23,26);
    vec3 n0 = normalize(vN0);
    vec3 V = normalize(cameraPosition - vW);
    float F = uFlatF;
    float w3 = 1. - smoothstep(.15,.75,F), w2 = smoothstep(.30,.95,F);
    float d3 = clamp(dot(n0, normalize(vec3(-.55,.62,.55))), 0., 1.);
    float rim = pow(1. - clamp(dot(n0,V),0.,1.), 3.) * (1. - F);
    float hgt = smoothstep(1.,40.,vH);
    float onPeak = smoothstep(1.2,3.5,vH);
    float far = smoothstep(250.,450., distance(cameraPosition, vW)) * (1. - F);
    vec3 fill = bg * (.90 + .34*d3*onPeak) + vec3(.010,.014,.015) * hgt;
    float lit = .48 + .52*d3;
    // 立体：一条条横切线，光顺着线往右流
    float zv = vW.z / 2.1;
    float zf = abs(fract(zv-.5)-.5) / fwidth(zv);
    float zl = 1. - clamp(zf-.05,0.,1.), zg = exp(-zf*zf/7.);
    float li = floor(zv+.5);
    float r1 = h21(vec2(li,3.7)), r2 = h21(vec2(li,9.1));
    float s3 = fract(vW.x*.011 - uTime*(.13+.19*r1) + r1*17.);
    float comet3 = pow(s3,7.) * smoothstep(1.,.965,s3) * step(.30,r2);
    float a3 = zl*(.15 + .82*onPeak*(.36+.64*hgt)*lit*(1.-.45*far) + .60*onPeak*rim*(1.-.3*far));
    a3 += zg*onPeak*(.04+.10*hgt)*(1.-.5*far);
    float flow3 = (zl + zg*.60) * comet3 * (.30+.70*onPeak) * (1.-.4*far);
    // 平面：一圈圈等高线，光绕着山转
    float hv2 = vH / 1.7;
    float hf = abs(fract(hv2-.5)-.5) / fwidth(hv2);
    float cl = 1. - clamp(hf-.05,0.,1.), cg = exp(-hf*hf/7.);
    float cmv = vH / 8.5;
    float cm = 1. - clamp(abs(fract(cmv-.5)-.5)/fwidth(cmv)-.4,0.,1.);
    float ci = floor(hv2+.5);
    float q1 = h21(vec2(ci,5.3)), q2 = h21(vec2(ci,1.9));
    float ang = atan(vW.z-vPc.y, vW.x-vPc.x);
    float s2 = fract(ang/6.2831853 - uTime*(.035+.045*q1) + q1*9.);
    float seam = 1. - smoothstep(.0,.6, length(fwidth(vPc)));
    float comet2 = pow(s2,5.) * smoothstep(1.,.965,s2) * step(.42,q2) * seam;
    float a2 = cl*(.12 + .62*onPeak*lit) + cm*(.14 + .42*onPeak) + cg*onPeak*.06;
    float flow2 = (cl + cg*.60) * comet2 * onPeak;
    float a = a3*w3 + a2*w2 + zl*.10*(1.-onPeak)*w2;
    float flow = (flow3*w3 + flow2*w2) * uFlow;
    vec3 lc = mix(hx(188,203,202), hx(250,246,234), hgt);
    vec3 lime = hx(214,242,74);
    float sel = smoothstep(.3,.7,vClr);
    float pulse = .84 + .16*sin(uTime*1.5 - vW.z*.10 + vW.x*.04);
    lc = mix(lc, lime, sel);
    a = mix(a, ((zl*.98 + zg*.42)*w3 + (cl*.98 + cg*.42)*w2)*pulse, sel);
    float hv = uHov.z > 0. ? (1. - smoothstep(uHov.z*.8, uHov.z*1.2, length(vW.xz-uHov.xy)))*uHovA : 0.;
    a *= 1. + .6*hv*onPeak;
    fill += vec3(.014,.019,.020)*hv*onPeak;
    vec3 water = hx(111,183,201);
    lc = mix(lc, water, vWat);
    float rv = length(vW.xz-uLake)/2.6 - uTime*.10;
    float rf = abs(fract(rv-.5)-.5) / fwidth(rv);
    float core = smoothstep(6.,11., length(vW.xz-(uLake+vec2(0.,3.))));
    float wl = vWat*((1.-clamp(rf,0.,1.))*.72 + exp(-rf*rf/7.)*.16)*core;
    a *= mix(1., core, vWat);
    vec3 flowCol = mix(hx(176,232,255), hx(246,255,176), sel);
    vec3 col = fill + lc*a + flowCol*flow*1.2*(1.-vWat) + water*wl + lime*sel*.04;
    float d6 = length(vW.xz-uCenter);
    col = mix(col, bg, smoothstep(uFade.x, uFade.y, d6));
    gl_FragColor = vec4(col, 1.);
  }`;
