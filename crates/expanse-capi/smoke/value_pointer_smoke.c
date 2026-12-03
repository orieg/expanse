/*
 * Compile-only parity check for the value-returning Judy macros (COMPAT.md
 * D11). The published man pages declare the value pointer `Word_t *`;
 * consumers such as php-judy declare it `Pvoid_t *` instead. GCC 14 and later
 * reject an incompatible pointer assignment by default, and the stock header
 * accepts both forms, so this translation unit must compile cleanly against
 * either header with the error made explicit:
 *
 *   cc -std=c11 -Werror=incompatible-pointer-types -c value_pointer_smoke.c
 *
 * The differential-oracle job builds it against the stock header and against
 * include/Judy.h. Nothing here is linked or run.
 */
#include <stdint.h>
#include <Judy.h>

void value_pointer_smoke(void);

void value_pointer_smoke(void)
{
    Pvoid_t l = (Pvoid_t) NULL, sl = (Pvoid_t) NULL, hs = (Pvoid_t) NULL;
    Word_t index = 1, nth = 1;
    uint8_t key[16] = "key";
    PWord_t pw;
    Pvoid_t *pv;

    JLI(pw, l, index); JLI(pv, l, index);
    JLG(pw, l, index); JLG(pv, l, index);
    JLBC(pw, l, nth, index); JLBC(pv, l, nth, index);
    JLF(pw, l, index); JLF(pv, l, index);
    JLN(pw, l, index); JLN(pv, l, index);
    JLL(pw, l, index); JLL(pv, l, index);
    JLP(pw, l, index); JLP(pv, l, index);

    JSLI(pw, sl, key); JSLI(pv, sl, key);
    JSLG(pw, sl, key); JSLG(pv, sl, key);
    JSLF(pw, sl, key); JSLF(pv, sl, key);
    JSLN(pw, sl, key); JSLN(pv, sl, key);
    JSLL(pw, sl, key); JSLL(pv, sl, key);
    JSLP(pw, sl, key); JSLP(pv, sl, key);

    JHSI(pw, hs, key, 3); JHSI(pv, hs, key, 3);
    JHSG(pw, hs, key, 3); JHSG(pv, hs, key, 3);

    (void) pw;
    (void) pv;
}
