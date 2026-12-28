// Uses the library, which it is either linked with, or loads itself (if it has an argument).
#include <dlfcn.h>
#include <stdint.h>
#include <stdio.h>

static void each(const char *w, size_t n) { printf("%s: %zu\n", w, n); }

typedef struct { uint8_t tag; union { double circle; uint32_t id; }; } Shape;
typedef struct { int tag; union { uint8_t byte; float number; }; } Small;
typedef struct { uint8_t tag; uint64_t a, b; } Large;
typedef struct { double a; uint32_t b; } Mixed;
typedef struct { int64_t a, b; } Pair;

static Mixed asked(int64_t a, int64_t b, int64_t c, int64_t d, int64_t e, Pair x, int64_t f, Mixed m, Mixed n) {
    printf("%ld %ld %ld %ld %ld (%ld %ld) %ld (%g %u) (%g %u)\n", (long)a, (long)b, (long)c, (long)d, (long)e, (long)x.a, (long)x.b, (long)f, m.a, m.b, n.a, n.b);
    return (Mixed){m.a + n.a, m.b + n.b};
}
static Shape ask(Shape s) {
    printf("shape %d %g\n", s.tag, s.tag == 1 ? s.circle : s.tag == 2 ? s.id : 0);
    return s;
}

#ifdef LOAD
#define FIND(type, name) __typeof__((type)0) name = (type)dlsym(lib, #name); if (!name) { printf("no %s\n", #name); return 1; }
#else
extern const int foreign_version;
extern int foreign_level;
size_t foreign_note(int64_t);
int64_t foreign_threads(int);
int foreign_divide(int, int, int *) __asm__("foreign.divide");
size_t foreign_words(const char *, void (*)(const char *, size_t));
size_t foreign_total(void);
Shape foreign_shape(Shape, Shape (*)(Shape));
Small foreign_small(Small);
Large foreign_large(Large);
void *foreign_pointer(void);
Mixed foreign_split(int64_t, int64_t, int64_t, int64_t, int64_t, Pair, int64_t, Mixed, Mixed, Mixed (*)(int64_t, int64_t, int64_t, int64_t, int64_t, Pair, int64_t, Mixed, Mixed));
int foreign_print(char *, size_t, Mixed, const char *, ...);
#endif

int main(int argc, char **argv) {
    int wrong = 1;
#ifdef LOAD
    void *lib = dlopen(argv[1], RTLD_NOW);
    if (!lib) { printf("%s\n", dlerror()); return 1; }
    FIND(size_t (*)(int64_t), foreign_note)
    FIND(int64_t (*)(int), foreign_threads)
    FIND(size_t (*)(const char *, void (*)(const char *, size_t)), foreign_words)
    FIND(size_t (*)(void), foreign_total)
    FIND(Shape (*)(Shape, Shape (*)(Shape)), foreign_shape)
    FIND(Small (*)(Small), foreign_small)
    FIND(Large (*)(Large), foreign_large)
    FIND(void *(*)(void), foreign_pointer)
    FIND(Mixed (*)(int64_t, int64_t, int64_t, int64_t, int64_t, Pair, int64_t, Mixed, Mixed, Mixed (*)(int64_t, int64_t, int64_t, int64_t, int64_t, Pair, int64_t, Mixed, Mixed)), foreign_split)
    FIND(int (*)(char *, size_t, Mixed, const char *, ...), foreign_print)
    int *level = dlsym(lib, "foreign_level");
    const int *version = dlsym(lib, "foreign_version");
    int (*foreign_divide)(int, int, int *) = dlsym(lib, "foreign.divide");
    printf("others: %d %d\n", dlsym(lib, "rust_eh_personality") != 0, dlsym(lib, "malloc") != 0);
    *level = 3;
    printf("version %d\n", *version);
#else
    foreign_level = 3;
    printf("version %d\n", foreign_version);
#endif
    foreign_note(1);
    printf("%zu notes\n", foreign_note(2));
    printf("threads: %ld\n", (long)foreign_threads(5));
    printf("%zu notes, %zu in all\n", foreign_note(3), foreign_total());
    int result = foreign_divide(17, 5, &wrong);
    printf("%d %d\n", result, wrong);
    foreign_divide(1, 0, &wrong);
    printf("wrong: %d\n", wrong);
    printf("%zu bytes\n", foreign_words("to be or not To Be", each));
    Shape s = {0};
    for (int k = 0; k < 4; k++) s = foreign_shape(s, ask);
    Small m = {.tag = 0, .byte = 7};
    m = foreign_small(m);
    printf("small %d %g\n", m.tag, m.number);
    m = foreign_small(m);
    printf("small %d %d\n", m.tag, m.byte);
    Large l = {.tag = 0, .a = 2, .b = 9};
    for (int k = 0; k < 3; k++, l = foreign_large(l)) printf("large %d %d %d\n", l.tag, (int)l.a, (int)l.b);
    Mixed r = foreign_split(1, 2, 3, 4, 5, (Pair){10, 20}, 6, (Mixed){1.5, 7}, (Mixed){2.5, 8}, asked);
    printf("split %g %u\n", r.a, r.b);
    Pair p = ((Pair(*)(Pair))foreign_pointer())((Pair){3, 4});
    printf("pointer %ld %ld\n", (long)p.a, (long)p.b);
    char text[64];
    int n = foreign_print(text, sizeof text, (Mixed){100, 2}, "%d %s %g %g %g %g %g %g %g %ld", 2.0, 10, 3.0, 100, 7, "text", 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.5, 1L << 40);
    printf("%d %s\n", n, text);
    return 0;
}
