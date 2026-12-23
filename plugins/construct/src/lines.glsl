// Построительные линии и то, что они уже открыли. Линии видны поверх окна;
// там, где его ещё нет, их рисует форма.

uniform vec4 line[12];  // откуда и куда, точки монитора
uniform vec2 run[12];   // видимая часть, от начала линии
uniform float lines;
uniform vec4 pen;       // толщина, штрих, пробел, насколько видны
uniform vec4 ink;
uniform vec4 origin;    // откуда идут линии и сколько до дальнего края
uniform vec2 front;     // докуда открыто и ширина мягкого края

float shape(vec2 p) {
    float d = 100000.0;
    for (int i = 0; i < 12; i++) {
        if (float(i) >= lines) break;
        vec2 a = line[i].xy;
        vec2 way = line[i].zw - a;
        float size = max(length(way), 0.001);
        way /= size;
        float along = dot(p - a, way);
        float side = abs(dot(p - a, vec2(-way.y, way.x))) - pen.x * 0.5;
        float one = max(side, max(run[i].x - along, along - run[i].y));
        if (pen.y > 0.0 && pen.z > 0.0) {
            one = max(one, mod(along, pen.y + pen.z) - pen.y);
        }
        d = min(d, one);
    }
    return d;
}

vec4 paint(vec2 p, float d) {
    return vec4(ink.rgb, ink.a * pen.w);
}

vec4 content(vec2 p, float d) {
    vec2 away = abs(p - origin.xy) / origin.zw;
    float at = min((away.x + away.y) * 0.5, 1.0);
    float open = clamp((front.x - at) / front.y, 0.0, 1.0);
    float over = clamp(0.5 - d * pixel, 0.0, 1.0) * ink.a * pen.w;
    // Не умножить на open — под проявляющимся окном линия легла бы дважды.
    return mix(picture(p), vec4(ink.rgb, 1.0), over) * open;
}
