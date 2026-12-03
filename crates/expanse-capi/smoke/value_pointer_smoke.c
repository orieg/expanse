/*
 * Value-pointer parity for the value-returning Judy macros (docs/COMPAT.md
 * D11). The published man pages declare the value pointer `Word_t *`;
 * consumers such as php-judy declare it `Pvoid_t *` instead. GCC 14 and
 * later reject an incompatible pointer assignment by default, and the stock
 * header accepts both forms. The differential-oracle job compiles this file
 * with that error made explicit, against the stock header and library and
 * against include/Judy.h and libexpanse, and runs both builds:
 *
 *   cc -std=c11 -Werror=incompatible-pointer-types value_pointer_smoke.c ...
 *
 * Every one of the 15 macros is called with a `Word_t *` and with a
 * `Pvoid_t *`; both must reach the same value word holding the value written
 * through the other. It exits 1 on the first mismatch and prints "ok" only
 * if every check held.
 */
#include <stdint.h>
#include <stdio.h>
#include <Judy.h>

static int failures;

#define CHECK(cond)                                                     \
    do {                                                                \
        if (!(cond)) {                                                  \
            printf("FAIL %s:%d: %s\n", __FILE__, __LINE__, #cond);      \
            failures++;                                                 \
        }                                                               \
    } while (0)

/* Both pointers name the same value word, and it holds `want`. */
#define SAME(pw, pv, want)                                              \
    do {                                                                \
        CHECK((pw) != NULL && (pv) != NULL);                            \
        if ((pw) != NULL && (pv) != NULL) {                             \
            CHECK((void *)(pw) == (void *)(pv));                        \
            CHECK(*(pw) == (want));                                     \
            CHECK((Word_t)*(pv) == (want));                             \
        }                                                               \
    } while (0)

int main(void)
{
    Pvoid_t l = (Pvoid_t) NULL, sl = (Pvoid_t) NULL, hs = (Pvoid_t) NULL;
    PWord_t pw;
    Pvoid_t *pv;
    Word_t index, rc;
    uint8_t key[16] = "key";
    uint8_t buf[16];

    /* JudyL: write through a Word_t *, read back through a Pvoid_t *, and the
     * reverse; then every read macro in both forms. */
    index = 7;
    JLI(pw, l, index);
    CHECK(pw != NULL);
    if (pw != NULL) *pw = 42;
    JLI(pv, l, index);
    SAME(pw, pv, 42);
    if (pv != NULL) *pv = (Pvoid_t) 43;
    JLG(pw, l, index); JLG(pv, l, index); SAME(pw, pv, 43);
    index = 0; JLBC(pw, l, 1, index); index = 0; JLBC(pv, l, 1, index); SAME(pw, pv, 43);
    index = 0; JLF(pw, l, index); index = 0; JLF(pv, l, index); SAME(pw, pv, 43);
    index = 0; JLN(pw, l, index); index = 0; JLN(pv, l, index); SAME(pw, pv, 43);
    index = 100; JLL(pw, l, index); index = 100; JLL(pv, l, index); SAME(pw, pv, 43);
    index = 100; JLP(pw, l, index); index = 100; JLP(pv, l, index); SAME(pw, pv, 43);

    /* JudySL. */
    JSLI(pw, sl, key);
    CHECK(pw != NULL);
    if (pw != NULL) *pw = 44;
    JSLI(pv, sl, key);
    SAME(pw, pv, 44);
    JSLG(pw, sl, key); JSLG(pv, sl, key); SAME(pw, pv, 44);
    buf[0] = '\0'; JSLF(pw, sl, buf); buf[0] = '\0'; JSLF(pv, sl, buf); SAME(pw, pv, 44);
    buf[0] = '\0'; JSLN(pw, sl, buf); buf[0] = '\0'; JSLN(pv, sl, buf); SAME(pw, pv, 44);
    buf[0] = 0xFF; buf[1] = '\0'; JSLL(pw, sl, buf);
    buf[0] = 0xFF; buf[1] = '\0'; JSLL(pv, sl, buf); SAME(pw, pv, 44);
    buf[0] = 0xFF; buf[1] = '\0'; JSLP(pw, sl, buf);
    buf[0] = 0xFF; buf[1] = '\0'; JSLP(pv, sl, buf); SAME(pw, pv, 44);

    /* JudyHS. */
    JHSI(pw, hs, key, 3);
    CHECK(pw != NULL);
    if (pw != NULL) *pw = 45;
    JHSI(pv, hs, key, 3);
    SAME(pw, pv, 45);
    JHSG(pw, hs, key, 3); JHSG(pv, hs, key, 3); SAME(pw, pv, 45);

    JLFA(rc, l);
    JSLFA(rc, sl);
    JHSFA(rc, hs);
    (void) rc;

    if (failures != 0) {
        printf("%d check(s) failed\n", failures);
        return 1;
    }
    printf("ok\n");
    return 0;
}
