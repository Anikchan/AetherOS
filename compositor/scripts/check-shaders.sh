#!/usr/bin/env bash
# Compile-check the glass shader sources (P3-T05) without a GPU device.
#
# The shaders are GLSL ES 1.00 fragment stages with no `#version` of their own
# (smithay 0.7.0 never adds one; an unversioned source compiles as 100). Each
# carry a single define-marker line that the renderer substitutes with variant
# `#define`s - and it substitutes with a *replace-all* of the literal token, so
# this script builds every variant the renderer builds (normal, NO_ALPHA,
# EXTERNAL and the DEBUG_FLAGS debug copy). That expansion is the check that
# matters: on 2026-11-29 the marker token was also mentioned in the prose
# comments, the renderer injected `#define`s into the middle of those comments
# and every glass program failed to compile on the device, while a
# non-expanded compile check stayed green.
#
# On macOS it strips the ES-only `precision` qualifiers and compiles/links each
# fragment stage against the smithay texture vertex shader with the system
# OpenGL framework (desktop GLSL 1.20, which shares the `varying` /
# `texture2D` syntax used here); on Linux it uses `glslangValidator -S frag`
# when installed; otherwise it reports SKIP (it never fails for a missing tool).
#
# It validates syntax, declarations and types. It does *not* prove the shaders
# run on the target GPU: see compositor/README.md, "Hardware-gated validation".
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
shaders=(
  "$root/src/shaders/glass_downsample.frag"
  "$root/src/shaders/glass_upsample.frag"
  "$root/src/shaders/glass_composite.frag"
)

for shader in "${shaders[@]}"; do
  [ -f "$shader" ] || { echo "missing shader: $shader" >&2; exit 1; }
done

if [ "$(uname -s)" = "Darwin" ]; then
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' EXIT
  cat > "$tmp/main.c" <<'EOF'
/* Desktop-GLSL compile/link check for the Kuttu-OS glass fragment shaders. */
#include <OpenGL/gl.h>
#include <OpenGL/OpenGL.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static char *slurp(const char *path) {
  FILE *f = fopen(path, "rb");
  if (!f) { perror(path); exit(2); }
  fseek(f, 0, SEEK_END);
  long n = ftell(f);
  fseek(f, 0, SEEK_SET);
  char *buf = calloc(1, n + 1);
  if (fread(buf, 1, n, f) != (size_t)n) { exit(2); }
  fclose(f);
  return buf;
}

static char *desktopize(const char *src) {
  char *out = calloc(1, strlen(src) + 128);
  strcat(out, "#version 120\n");
  char *copy = strdup(src);
  char *line = strtok(copy, "\n");
  while (line) {
    char *trim = line;
    while (*trim == ' ' || *trim == '\t') { trim++; }
    if (strncmp(trim, "precision ", 10) != 0) {
      strcat(out, line);
      strcat(out, "\n");
    }
    line = strtok(NULL, "\n");
  }
  free(copy);
  return out;
}

/* smithay's `texture_program` substitutes the define marker with
 * `str::replace`, i.e. at *every* occurrence of the literal token. Mirror that
 * exactly, so a second mention of the token (even inside a comment) is caught
 * here instead of on the device. */
#define MARKER "//_DEFINES_"
static char *expand(const char *src, const char *defines) {
  size_t marker = strlen(MARKER);
  size_t grown = strlen(src) + strlen(defines) * 8 + 1;
  char *out = calloc(1, grown);
  const char *rest = src;
  for (;;) {
    const char *hit = strstr(rest, MARKER);
    if (!hit) { strcat(out, rest); break; }
    size_t head = (size_t)(hit - rest);
    strncat(out, rest, head);
    strcat(out, defines);
    rest = hit + marker;
  }
  return out;
}

/* The variant #define sets smithay compiles for every custom texture shader. */
static const char *VARIANTS[][2] = {
    {"normal", ""},
    {"NO_ALPHA", "#define NO_ALPHA\n"},
    {"EXTERNAL", "#define EXTERNAL\n"},
    {"DEBUG_FLAGS", "#define DEBUG_FLAGS\n"},
    {"NO_ALPHA+DEBUG_FLAGS", "#define NO_ALPHA\n#define DEBUG_FLAGS\n"},
};

static GLuint compile(GLenum type, const char *src, const char *name) {
  GLuint shader = glCreateShader(type);
  glShaderSource(shader, 1, &src, NULL);
  glCompileShader(shader);
  GLint ok = 0;
  glGetShaderiv(shader, GL_COMPILE_STATUS, &ok);
  char log[8192] = {0};
  glGetShaderInfoLog(shader, sizeof(log) - 1, NULL, log);
  printf("%-44s %s%s%s\n", name, ok ? "OK" : "FAIL", log[0] ? " :: " : "", log);
  if (!ok) { exit(1); }
  return shader;
}

int main(int argc, char **argv) {
  CGLPixelFormatAttribute attrs[] = {kCGLPFAAccelerated, (CGLPixelFormatAttribute)0};
  CGLPixelFormatObj pix;
  GLint npix = 0;
  if (CGLChoosePixelFormat(attrs, &pix, &npix) != kCGLNoError || !pix) {
    CGLPixelFormatAttribute soft[] = {(CGLPixelFormatAttribute)0};
    CGLChoosePixelFormat(soft, &pix, &npix);
  }
  CGLContextObj ctx;
  CGLCreateContext(pix, NULL, &ctx);
  CGLSetCurrentContext(ctx);

  /* The vertex stage smithay's `compile_custom_texture_shader` links against. */
  const char *vert =
      "#version 120\n"
      "uniform mat3 matrix;\nuniform mat3 tex_matrix;\n"
      "attribute vec2 vert;\nattribute vec4 vert_position;\n"
      "varying vec2 v_coords;\n"
      "void main() { vec3 p = vec3(vert, 1.0);"
      " v_coords = (tex_matrix * p).xy;"
      " gl_Position = vec4(matrix * p, 1.0); }\n";

  int failures = 0;
  for (int i = 1; i < argc; i++) {
    char *src = desktopize(slurp(argv[i]));
    GLuint vs = compile(GL_VERTEX_SHADER, vert, "texture.vert (smithay)");
    for (size_t v = 0; v < sizeof(VARIANTS) / sizeof(VARIANTS[0]); v++) {
      char label[512];
      snprintf(label, sizeof(label), "%s [%s]", argv[i], VARIANTS[v][0]);
      char *variant = expand(src, VARIANTS[v][1]);
      GLuint fs = compile(GL_FRAGMENT_SHADER, variant, label);
      GLuint prog = glCreateProgram();
      glAttachShader(prog, vs);
      glAttachShader(prog, fs);
      glBindAttribLocation(prog, 0, "vert");
      glLinkProgram(prog);
      GLint ok = 0;
      glGetProgramiv(prog, GL_LINK_STATUS, &ok);
      char log[8192] = {0};
      glGetProgramInfoLog(prog, sizeof(log) - 1, NULL, log);
      printf("%-44s %s%s%s\n", "  link", ok ? "OK" : "FAIL", log[0] ? " :: " : "", log);
      if (!ok) { failures++; }
      free(variant);
    }
    free(src);
  }
  printf(failures ? "RESULT: %d failure(s)\n" : "RESULT: all glass shaders compile\n", failures);
  return failures ? 1 : 0;
}
EOF
  clang -o "$tmp/check" "$tmp/main.c" -framework OpenGL -Wno-deprecated-declarations
  "$tmp/check" "${shaders[@]}"
elif command -v glslangValidator >/dev/null 2>&1; then
  for shader in "${shaders[@]}"; do
    # glslang wants `#version 100`; build every variant smithay builds, so a
    # define marker that is also mentioned in prose fails here.
    for defines in "" "#define NO_ALPHA" "#define EXTERNAL" "#define DEBUG_FLAGS"; do
      tmp_shader="$(mktemp)"
      {
        echo "#version 100"
        # replace *all* occurrences of the marker, exactly like `str::replace`
        awk -v repl="$defines" '{
          while ((i = index($0, "//_DEFINES_")) > 0) {
            $0 = substr($0, 1, i - 1) repl substr($0, i + 11)
          }
          print
        }' "$shader"
      } > "$tmp_shader"
      glslangValidator -S frag "$tmp_shader" || exit 1
      rm -f "$tmp_shader"
    done
  done
  echo "RESULT: all glass shaders compile"
else
  echo "SKIP: no shader compiler found (macOS OpenGL framework or glslangValidator)"
fi
