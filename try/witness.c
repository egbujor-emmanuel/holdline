/* Not for main. Runs in a machine that is moved, and asks whether its memory and its processor still belong together.
 *
 * It counts in a register and writes the count to one page after another. A page must hold the count of the round before
 * when its turn comes. One that is behind has lost a write; one that is ahead was written by a processor whose state is
 * older than its memory. FAST pages are written every round, one of SLOW each round. No library, so it is 2 kB. */
typedef unsigned long u64;
#define FAST 1024
#define SLOW 4096
#define WORDS 512
static volatile u64 fast[FAST][WORDS] __attribute__((aligned(4096)));
static volatile u64 slow[SLOW][WORDS] __attribute__((aligned(4096)));
static char text[256];
static u64 used;

static long call(long n, long a, long b, long c) {
	long r;
	__asm__ volatile("syscall" : "=a"(r) : "a"(n), "D"(a), "S"(b), "d"(c) : "rcx", "r11", "memory");
	return r;
}
static void word(const char *s) { while (*s) text[used++] = *s++; }
static void number(long v) {
	char d[24]; int n = 0; u64 u = v < 0 ? -(u64)v : (u64)v;
	if (v < 0) text[used++] = '-';
	do d[n++] = '0' + u % 10; while (u /= 10);
	while (n) text[used++] = d[--n];
}
static void end(void) { text[used++] = '\n'; call(1, 1, (long)text, (long)used); used = 0; }

void _start(void) {
	register u64 round __asm__("r12") = 1;
	word("WITNESS begins"); end();
	for (;; round++) {
		u64 behind = 0, ahead = 0, told = 0; long least = 0, most = 0;
		for (register u64 i __asm__("r13") = 0; i <= FAST; i++) {
			u64 at = round % SLOW, wants = i < FAST ? round - 1 : round > SLOW ? round - SLOW : 0;
			volatile u64 *page = i < FAST ? &fast[i][i % WORDS] : &slow[at][at % WORDS];
			long off = (long)(*page - wants);
			if (__builtin_expect(off != 0, 0)) {
				if (off < 0) behind++; else ahead++;
				if (off < least) least = off;
				if (off > most) most = off;
				if (told++ < 6) { word("WITNESS round "); number(round); word(i < FAST ? " page " : " slow page "); number(i < FAST ? i : at); word(" is off by "); number(off); end(); }
			}
			*page = round;
		}
		if (behind | ahead) { word("WITNESS SAW round "); number(round); word(": behind "); number(behind); word(", ahead "); number(ahead); word(", from "); number(least); word(" to "); number(most); end(); }
		if (round % 400000 == 0) { word("WITNESS at round "); number(round); end(); }
	}
}
