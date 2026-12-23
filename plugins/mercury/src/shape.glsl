// Плоская ртуть: скруглённые плашки, стенка, из которой они вытекают,
// перешейки и капли сливаются гладким минимумом. Без бликов и теней — цвет
// плашки и тонкая черта по краю.

uniform vec4 body[6];   // середина и половины сторон
uniform vec2 soft[6];   // скругление и фаза ряби
uniform float bodies;
uniform vec4 wall;      // нормаль, отступ, вязкость; вязкость < 0 — стенки нет
uniform vec4 film;      // плёнка на стенке: толщина, рябь, фаза
uniform vec4 neck[3];   // откуда и куда
uniform vec4 thick[3];  // толщина в начале, в конце, посередине; вязкость
uniform float necks;
uniform vec4 drop[4];   // середина, радиус, вытянутость
uniform float drops;
uniform vec4 plate[6];  // плашки, какими они станут: угол и размер
uniform float plates;
uniform vec4 look;      // рябь, черта, насколько ещё жидкая, видно содержимое
uniform float rest;     // видно то, что вокруг плашек
uniform vec4 fill;
uniform vec4 ink;

float smooth_min(float a, float b, float k) {
    if (k < 0.5) return min(a, b);
    float h = max(k - abs(a - b), 0.0) / k;
    return min(a, b) - h * h * k * 0.25;
}

float body_at(vec2 p, vec4 b, vec2 s) {
    vec2 c = p - b.xy;
    vec2 h = b.zw + look.x * sin(c.yx / vec2(47.0, 61.0) + s.y * vec2(1.0, -1.3));
    float r = min(s.x, min(b.z, b.w));
    vec2 q = abs(c) - h + r;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

float neck_at(vec2 p, vec4 n, vec4 t) {
    vec2 d = n.zw - n.xy;
    float at = clamp(dot(p - n.xy, d) / max(dot(d, d), 1.0), 0.0, 1.0);
    float r = t.x * (1.0 - at) * (1.0 - at) + t.y * at * at + t.z * 2.0 * at * (1.0 - at);
    return length(p - n.xy - d * at) - r;
}

float shape(vec2 p) {
    float d = 100000.0;
    if (wall.w >= 0.0) {
        d = dot(p, wall.xy) - wall.z - film.x
            - film.y * sin(dot(p, abs(wall.yx)) / 83.0 + film.z);
    }
    for (int i = 0; i < 6; i++) {
        if (float(i) >= bodies) break;
        d = smooth_min(d, body_at(p, body[i], soft[i]), max(wall.w, 0.0));
    }
    for (int i = 0; i < 3; i++) {
        if (float(i) >= necks) break;
        d = smooth_min(d, neck_at(p, neck[i], thick[i]), thick[i].w);
    }
    for (int i = 0; i < 4; i++) {
        if (float(i) >= drops) break;
        vec2 c = p - drop[i].xy;
        c.y /= drop[i].w;
        d = min(d, length(c) - drop[i].z);
    }
    return d;
}

vec4 paint(vec2 p, float d) {
    float line = exp(-(d + 1.0) * (d + 1.0) / 0.7) * look.y * (1.0 + 0.7 * look.z);
    return vec4(mix(fill.rgb, ink.rgb, clamp(line, 0.0, 1.0)), fill.a);
}

vec4 content(vec2 p, float d) {
    float cover = clamp(0.5 - d * pixel, 0.0, 1.0);
    for (int i = 0; i < 6; i++) {
        if (float(i) >= plates) break;
        vec2 a = step(plate[i].xy, p) * step(p, plate[i].xy + plate[i].zw);
        if (a.x * a.y > 0.5) {
            // Плашка ещё не дотекла: под ней то же, что рядом с ней, —
            // затемнение под лаунчером, а не дыра в нём.
            vec4 around = picture(vec2(plate[i].x - 2.0, p.y));
            return picture(p) * cover * look.w + around * rest * (1.0 - cover);
        }
    }
    return picture(p) * rest * (1.0 - cover);
}
