/* A minimal OpenFX host for tests, compiled against the real headers.
 *
 * usage: mock_host plugin key=value...
 *   in= out=      raw RGBA, tightly packed, first row = bounds y1 (bottom)
 *   w= h= depth=byte|short|float   org=x,y (image bounds origin)
 *   pad=N         extra bytes per row          neg=1  negative row bytes
 *   win=x1,y1,x2,y2 (default: whole image)     scale= time= premult=
 *   nosource=1 abort=1 comps=alpha             p.NAME=v[,v,v]
 *
 * Exits non-zero, with a message, on any API misuse by the plug-in: unknown
 * property names, type mismatches, unreleased images, or writes outside the
 * render window. */
#include <dlfcn.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "ofxImageEffect.h"

#define FAIL(...) do { fprintf(stderr, "mock_host: " __VA_ARGS__); fputc('\n', stderr); exit(1); } while (0)
#define CHECK(c) do { if (!(c)) FAIL("check failed at line %d: %s", __LINE__, #c); } while (0)

/* ---------- property sets ---------- */
typedef enum { T_PTR, T_STR, T_DBL, T_INT } Type;
typedef struct { void *p; char *s; double d; int i; } Val;
typedef struct { char name[96]; Type type; int n; Val v[80]; } Prop;
struct OfxPropertySetStruct { int n; Prop p[40]; };
typedef struct OfxPropertySetStruct Set;

/* every property this plug-in may legitimately write, spelled by the headers */
static const char *const WRITABLE[] = {
  kOfxPropLabel, kOfxPropPluginDescription, kOfxImageEffectPluginPropGrouping,
  kOfxImageEffectPropSupportedContexts, kOfxImageEffectPropSupportedPixelDepths,
  kOfxImageEffectPropSupportedComponents, kOfxImageEffectPluginRenderThreadSafety,
  kOfxImageEffectPluginPropHostFrameThreading, kOfxImageEffectPropSupportsTiles,
  kOfxImageEffectPropSupportsMultiResolution, kOfxImageEffectPropTemporalClipAccess,
  kOfxImageEffectPropSupportsMultipleClipDepths, kOfxImageEffectPropSupportsMultipleClipPARs,
  kOfxImageEffectFrameVarying, "OfxImageClipPropRoI_Source", kOfxParamPropDefault,
  kOfxParamPropMin, kOfxParamPropMax, kOfxParamPropDisplayMin, kOfxParamPropDisplayMax,
  kOfxParamPropHint, kOfxParamPropChoiceOption, kOfxParamPropPageChild,
};

static Prop *find(Set *s, const char *name) {
  for (int i = 0; i < s->n; i++)
    if (!strcmp(s->p[i].name, name)) return &s->p[i];
  return NULL;
}
static Val *slot(Set *s, const char *name, Type t, int index) {
  Prop *p = find(s, name);
  if (!p) {
    CHECK(s->n < 40);
    p = &s->p[s->n++];
    snprintf(p->name, sizeof p->name, "%s", name);
    p->type = t;
  }
  if (p->type != t) FAIL("property %s used with two types", name);
  CHECK(index >= 0 && index < 80);
  if (index >= p->n) p->n = index + 1;
  return &p->v[index];
}
static void known(const char *name) {
  for (size_t i = 0; i < sizeof WRITABLE / sizeof *WRITABLE; i++)
    if (!strcmp(WRITABLE[i], name)) return;
  FAIL("plug-in wrote unknown property '%s'", name);
}
static OfxStatus setPointer(OfxPropertySetHandle s, const char *n, int i, void *v) {
  known(n); slot(s, n, T_PTR, i)->p = v; return kOfxStatOK;
}
static OfxStatus setString(OfxPropertySetHandle s, const char *n, int i, const char *v) {
  known(n); slot(s, n, T_STR, i)->s = strdup(v); return kOfxStatOK;
}
static OfxStatus setDouble(OfxPropertySetHandle s, const char *n, int i, double v) {
  known(n); slot(s, n, T_DBL, i)->d = v; return kOfxStatOK;
}
static OfxStatus setInt(OfxPropertySetHandle s, const char *n, int i, int v) {
  known(n); slot(s, n, T_INT, i)->i = v; return kOfxStatOK;
}
static OfxStatus get(OfxPropertySetHandle s, const char *n, Type t, int i, Val **out) {
  Prop *p = find(s, n);
  if (!p) return kOfxStatErrUnknown;
  if (p->type != t) FAIL("property %s read with the wrong type", n);
  if (i < 0 || i >= p->n) return kOfxStatErrBadIndex;
  *out = &p->v[i];
  return kOfxStatOK;
}
#define GETTER(fn, T, tag, field)                                              \
  static OfxStatus fn(OfxPropertySetHandle s, const char *n, int i, T *out) {  \
    Val *v; OfxStatus st = get(s, n, tag, i, &v);                              \
    if (st == kOfxStatOK) *out = v->field;                                     \
    return st; }
GETTER(getPointer, void *, T_PTR, p)
GETTER(getString, char *, T_STR, s)
GETTER(getDouble, double, T_DBL, d)
GETTER(getInt, int, T_INT, i)

static OfxPropertySuiteV1 propSuite = {
  .propSetPointer = setPointer, .propSetString = setString,
  .propSetDouble = setDouble, .propSetInt = setInt,
  .propGetPointer = getPointer, .propGetString = getString,
  .propGetDouble = getDouble, .propGetInt = getInt,
};

/* host-side writes skip the plug-in name check */
static void hs(Set *s, const char *n, int i, const char *v) { slot(s, n, T_STR, i)->s = strdup(v); }
static void hi(Set *s, const char *n, int i, int v) { slot(s, n, T_INT, i)->i = v; }
static void hd(Set *s, const char *n, int i, double v) { slot(s, n, T_DBL, i)->d = v; }
static void hp(Set *s, const char *n, void *v) { slot(s, n, T_PTR, 0)->p = v; }

/* ---------- parameters ---------- */
struct OfxParamStruct { char name[64], type[64]; Set props; double v[3]; };
static struct OfxParamStruct params[64];
static int nparams;
struct OfxParamSetStruct { int dummy; };
static struct OfxParamSetStruct paramSet;

static struct OfxParamStruct *param(const char *name) {
  for (int i = 0; i < nparams; i++)
    if (!strcmp(params[i].name, name)) return &params[i];
  return NULL;
}
static OfxStatus paramDefine(OfxParamSetHandle set, const char *type, const char *name,
                             OfxPropertySetHandle *props) {
  CHECK(set == &paramSet && nparams < 64);
  if (param(name)) return kOfxStatErrExists;
  struct OfxParamStruct *p = &params[nparams++];
  snprintf(p->name, sizeof p->name, "%s", name);
  snprintf(p->type, sizeof p->type, "%s", type);
  if (props) *props = &p->props;
  return kOfxStatOK;
}
static OfxStatus paramGetHandle(OfxParamSetHandle set, const char *name, OfxParamHandle *out,
                                OfxPropertySetHandle *props) {
  CHECK(set == &paramSet);
  struct OfxParamStruct *p = param(name);
  if (!p) return kOfxStatErrUnknown;
  *out = p;
  if (props) *props = &p->props;
  return kOfxStatOK;
}
static OfxStatus paramGetValueAtTime(OfxParamHandle p, OfxTime time, ...) {
  (void)time;
  va_list ap;
  va_start(ap, time);
  if (!strcmp(p->type, kOfxParamTypeDouble))
    *va_arg(ap, double *) = p->v[0];
  else if (!strcmp(p->type, kOfxParamTypeRGB))
    for (int i = 0; i < 3; i++) *va_arg(ap, double *) = p->v[i];
  else if (!strcmp(p->type, kOfxParamTypeInteger) || !strcmp(p->type, kOfxParamTypeBoolean) ||
           !strcmp(p->type, kOfxParamTypeChoice))
    *va_arg(ap, int *) = (int)p->v[0];
  else FAIL("value read from a %s", p->type);
  va_end(ap);
  return kOfxStatOK;
}
static OfxParameterSuiteV1 paramSuite = {
  .paramDefine = paramDefine, .paramGetHandle = paramGetHandle,
  .paramGetValueAtTime = paramGetValueAtTime,
};

/* ---------- images and clips ---------- */
struct OfxImageClipStruct { const char *name; Set desc; };
static struct OfxImageClipStruct clips[2] = {{.name = "Source"}, {.name = "Output"}};
struct OfxImageEffectStruct { Set props; };
static struct OfxImageEffectStruct descriptor, instance;

static int W = 8, H = 8, ORG[2], PAD, NEG, PREMULT, NOSOURCE, ABORT, LIVE, BPP = 4;
static const char *DEPTH = kOfxBitDepthByte, *COMPS = kOfxImageComponentRGBA;
static unsigned char *buf[2]; /* Source, Output */
static long stride(void) { return (long)W * BPP + PAD; }
/* address of row y counted from the bounds bottom */
static unsigned char *row(int clip, int y) { return buf[clip] + (NEG ? H - 1 - y : y) * stride(); }

static OfxStatus getPropertySet(OfxImageEffectHandle e, OfxPropertySetHandle *out) {
  *out = &e->props; return kOfxStatOK;
}
static OfxStatus getParamSet(OfxImageEffectHandle e, OfxParamSetHandle *out) {
  (void)e; *out = &paramSet; return kOfxStatOK;
}
static OfxStatus clipDefine(OfxImageEffectHandle e, const char *name, OfxPropertySetHandle *out) {
  CHECK(e == &descriptor);
  for (int i = 0; i < 2; i++)
    if (!strcmp(clips[i].name, name)) { *out = &clips[i].desc; return kOfxStatOK; }
  FAIL("unexpected clip %s", name);
}
static OfxStatus clipGetHandle(OfxImageEffectHandle e, const char *name, OfxImageClipHandle *out,
                               OfxPropertySetHandle *props) {
  CHECK(e == &instance);
  for (int i = 0; i < 2; i++)
    if (!strcmp(clips[i].name, name)) {
      *out = &clips[i];
      if (props) *props = &clips[i].desc;
      return kOfxStatOK;
    }
  return kOfxStatErrUnknown;
}
static OfxStatus clipGetImage(OfxImageClipHandle c, OfxTime time, const OfxRectD *region,
                              OfxPropertySetHandle *out) {
  (void)time; (void)region;
  int which = (int)(c - clips);
  if (which == 0 && NOSOURCE) return kOfxStatFailed;
  Set *s = calloc(1, sizeof *s);
  hs(s, kOfxImageEffectPropComponents, 0, COMPS);
  hs(s, kOfxImageEffectPropPixelDepth, 0, DEPTH);
  hs(s, kOfxImageEffectPropPreMultiplication, 0,
     PREMULT ? kOfxImagePreMultiplied : kOfxImageUnPreMultiplied);
  int b[4] = {ORG[0], ORG[1], ORG[0] + W, ORG[1] + H};
  for (int i = 0; i < 4; i++) hi(s, kOfxImagePropBounds, i, b[i]);
  hi(s, kOfxImagePropRowBytes, 0, (int)(NEG ? -stride() : stride()));
  hp(s, kOfxImagePropData, row(which, 0));
  LIVE++;
  *out = s;
  return kOfxStatOK;
}
static OfxStatus clipReleaseImage(OfxPropertySetHandle s) { LIVE--; free(s); return kOfxStatOK; }
static OfxStatus clipGetRoD(OfxImageClipHandle c, OfxTime t, OfxRectD *r) {
  (void)c; (void)t;
  r->x1 = ORG[0]; r->y1 = ORG[1]; r->x2 = ORG[0] + W; r->y2 = ORG[1] + H;
  return kOfxStatOK;
}
static int aborted(OfxImageEffectHandle e) { (void)e; return ABORT; }
static OfxImageEffectSuiteV1 effectSuite = {
  .getPropertySet = getPropertySet, .getParamSet = getParamSet, .clipDefine = clipDefine,
  .clipGetHandle = clipGetHandle, .clipGetImage = clipGetImage,
  .clipReleaseImage = clipReleaseImage, .clipGetRegionOfDefinition = clipGetRoD,
  .abort = aborted,
};

static const void *fetchSuite(OfxPropertySetHandle host, const char *name, int version) {
  (void)host;
  if (version != 1) return NULL;
  if (!strcmp(name, kOfxPropertySuite)) return &propSuite;
  if (!strcmp(name, kOfxImageEffectSuite)) return &effectSuite;
  if (!strcmp(name, kOfxParameterSuite)) return &paramSuite;
  return NULL;
}

/* ---------- driver ---------- */
static OfxPlugin *plugin;
static OfxStatus call(const char *action, const void *h, Set *in, Set *out) {
  OfxStatus st = plugin->mainEntry(action, h, in, out);
  CHECK(LIVE == 0); /* every fetched image released before returning */
  return st;
}
static int listed(Set *s, const char *prop, const char *value) {
  Prop *p = find(s, prop);
  for (int i = 0; p && i < p->n; i++)
    if (!strcmp(p->v[i].s, value)) return 1;
  return 0;
}
static int ival(Set *s, const char *prop) {
  Prop *p = find(s, prop);
  if (!p || p->type != T_INT) FAIL("missing int property %s", prop);
  return p->v[0].i;
}

int main(int argc, char **argv) {
  CHECK(argc >= 2);
  const char *in = NULL, *out = NULL;
  int win[4], haveWin = 0;
  double scale = 1.0, time = 0.0;
  for (int i = 2; i < argc; i++) {
    char *k = argv[i], *v = strchr(k, '=');
    if (!strncmp(k, "p.", 2)) continue; /* applied after describe */
    CHECK(v); *v++ = 0;
    if (!strcmp(k, "in")) in = v;
    else if (!strcmp(k, "out")) out = v;
    else if (!strcmp(k, "w")) W = atoi(v);
    else if (!strcmp(k, "h")) H = atoi(v);
    else if (!strcmp(k, "pad")) PAD = atoi(v);
    else if (!strcmp(k, "neg")) NEG = atoi(v);
    else if (!strcmp(k, "org")) CHECK(sscanf(v, "%d,%d", &ORG[0], &ORG[1]) == 2);
    else if (!strcmp(k, "win")) haveWin = sscanf(v, "%d,%d,%d,%d", win, win + 1, win + 2, win + 3) == 4;
    else if (!strcmp(k, "scale")) scale = atof(v);
    else if (!strcmp(k, "time")) time = atof(v);
    else if (!strcmp(k, "premult")) PREMULT = atoi(v);
    else if (!strcmp(k, "nosource")) NOSOURCE = atoi(v);
    else if (!strcmp(k, "abort")) ABORT = atoi(v);
    else if (!strcmp(k, "comps")) COMPS = kOfxImageComponentAlpha;
    else if (!strcmp(k, "depth")) {
      if (!strcmp(v, "short")) { DEPTH = kOfxBitDepthShort; BPP = 8; }
      else if (!strcmp(v, "float")) { DEPTH = kOfxBitDepthFloat; BPP = 16; }
      else if (!strcmp(v, "half")) { DEPTH = kOfxBitDepthHalf; BPP = 8; }
    } else FAIL("unknown option %s", k);
  }
  if (!haveWin) { win[0] = ORG[0]; win[1] = ORG[1]; win[2] = ORG[0] + W; win[3] = ORG[1] + H; }

  void *lib = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
  if (!lib) FAIL("%s", dlerror());
  int (*count)(void) = (int (*)(void))dlsym(lib, "OfxGetNumberOfPlugins");
  OfxPlugin *(*nth)(int) = (OfxPlugin * (*)(int))dlsym(lib, "OfxGetPlugin");
  CHECK(count && nth && count() == 1 && nth(1) == NULL && nth(-1) == NULL);
  plugin = nth(0);
  CHECK(plugin && !strcmp(plugin->pluginApi, kOfxImageEffectPluginApi));
  CHECK(plugin->apiVersion == kOfxImageEffectPluginApiVersion);
  CHECK(!strcmp(plugin->pluginIdentifier, "app.grit.Dither"));
  CHECK(plugin->pluginVersionMajor == 1 && plugin->pluginVersionMinor == 0);

  static Set hostProps;
  OfxHost host = {&hostProps, fetchSuite};
  plugin->setHost(&host);
  CHECK(call(kOfxActionLoad, NULL, NULL, NULL) == kOfxStatOK);
  CHECK(call("OfxNoSuchAction", NULL, NULL, NULL) == kOfxStatReplyDefault);

  CHECK(call(kOfxActionDescribe, &descriptor, NULL, NULL) == kOfxStatOK);
  Set *d = &descriptor.props;
  CHECK(listed(d, kOfxImageEffectPropSupportedContexts, kOfxImageEffectContextFilter));
  CHECK(listed(d, kOfxImageEffectPropSupportedPixelDepths, kOfxBitDepthByte));
  CHECK(listed(d, kOfxImageEffectPropSupportedPixelDepths, kOfxBitDepthShort));
  CHECK(listed(d, kOfxImageEffectPropSupportedPixelDepths, kOfxBitDepthFloat));
  CHECK(listed(d, kOfxImageEffectPluginRenderThreadSafety, kOfxImageEffectRenderFullySafe));
  CHECK(ival(d, kOfxImageEffectPropSupportsTiles) == 0);

  Set ctx = {0};
  hs(&ctx, kOfxImageEffectPropContext, 0, kOfxImageEffectContextFilter);
  CHECK(call(kOfxImageEffectActionDescribeInContext, &descriptor, &ctx, NULL) == kOfxStatOK);
  for (int i = 0; i < 2; i++)
    CHECK(listed(&clips[i].desc, kOfxImageEffectPropSupportedComponents, kOfxImageComponentRGBA));

  /* instance values start at the declared defaults */
  for (int i = 0; i < nparams; i++) {
    Prop *def = find(&params[i].props, kOfxParamPropDefault);
    if (!strcmp(params[i].type, kOfxParamTypePage)) continue;
    CHECK(def);
    for (int c = 0; c < def->n; c++)
      params[i].v[c] = def->type == T_DBL ? def->v[c].d : def->v[c].i;
    Prop *opt = find(&params[i].props, kOfxParamPropChoiceOption);
    printf("param %s %s %d\n", params[i].name, params[i].type, opt ? opt->n : 0);
  }
  for (int i = 2; i < argc; i++) {
    if (strncmp(argv[i], "p.", 2)) continue;
    char *v = strchr(argv[i], '=');
    CHECK(v); *v++ = 0;
    struct OfxParamStruct *p = param(argv[i] + 2);
    if (!p) FAIL("no parameter %s", argv[i] + 2);
    sscanf(v, "%lf,%lf,%lf", &p->v[0], &p->v[1], &p->v[2]);
  }

  CHECK(call(kOfxActionCreateInstance, &instance, NULL, NULL) != kOfxStatFailed);

  static Set prefs, roiIn, roiOut, args;
  CHECK(call(kOfxImageEffectActionGetClipPreferences, &instance, NULL, &prefs) == kOfxStatOK);
  CHECK(ival(&prefs, kOfxImageEffectFrameVarying) == 1);
  hd(&roiIn, kOfxPropTime, 0, time);
  CHECK(call(kOfxImageEffectActionGetRegionsOfInterest, &instance, &roiIn, &roiOut) == kOfxStatOK);
  Prop *roi = find(&roiOut, "OfxImageClipPropRoI_Source");
  CHECK(roi && roi->n == 4 && roi->v[0].d == ORG[0] && roi->v[3].d == ORG[1] + H);

  size_t tight = (size_t)W * BPP, size = (size_t)stride() * H;
  buf[0] = malloc(size);
  buf[1] = malloc(size);
  memset(buf[0], 0x5c, size);
  memset(buf[1], 0xab, size);
  CHECK(in && out);
  FILE *f = fopen(in, "rb");
  CHECK(f);
  for (int y = 0; y < H; y++) CHECK(fread(row(0, y), 1, tight, f) == tight);
  fclose(f);

  hd(&args, kOfxPropTime, 0, time);
  for (int i = 0; i < 4; i++) hi(&args, kOfxImageEffectPropRenderWindow, i, win[i]);
  hd(&args, kOfxImageEffectPropRenderScale, 0, scale);
  hd(&args, kOfxImageEffectPropRenderScale, 1, scale);
  OfxStatus st = call(kOfxImageEffectActionRender, &instance, &args, NULL);
  printf("render %d\n", st);

  /* padding, and pixels outside the window, must be untouched */
  for (int y = 0; y < H; y++) {
    unsigned char *r = row(1, y);
    for (int b = 0; b < PAD; b++) CHECK(r[tight + b] == 0xab);
    for (int x = 0; x < W; x++) {
      int px = x + ORG[0], py = y + ORG[1];
      if (px >= win[0] && px < win[2] && py >= win[1] && py < win[3]) continue;
      for (int b = 0; b < BPP; b++) CHECK(r[x * BPP + b] == 0xab);
    }
  }
  f = fopen(out, "wb");
  CHECK(f);
  for (int y = 0; y < H; y++) CHECK(fwrite(row(1, y), 1, tight, f) == tight);
  fclose(f);

  CHECK(call(kOfxActionDestroyInstance, &instance, NULL, NULL) != kOfxStatFailed);
  CHECK(call(kOfxActionUnload, NULL, NULL, NULL) == kOfxStatOK);
  /* must survive an unload even though worker threads are still parked */
  CHECK(dlclose(lib) == 0);
  return 0;
}
