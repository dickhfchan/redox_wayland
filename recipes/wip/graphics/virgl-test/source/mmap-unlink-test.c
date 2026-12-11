/* mmap-unlink-test [DIR]: does a shared mapping of a deleted file write into
 * other files? Mesa (no memfd on Redox) keeps window buffers this way: create
 * a file, unlink it, mmap it shared, draw into it.
 * Maps an unlinked 16 KiB file, creates "victim" files with known text, then
 * fills the mapping and unmaps it, and checks the victims are unchanged.
 * Phase 2 frees the buffer first (unmap + close), then creates victims, which
 * can reuse the freed node, and maps each one read-only: RedoxFS used to keep
 * the freed node's page cache and hand it to the new file (and write it back
 * on unmap), which turned COSMIC theme files into window pixels. */
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

#define SIZE 16384
#define VICTIMS 8
#define STEP(...) do { fprintf(stderr, __VA_ARGS__); fputc('\n', stderr); } while (0)

int main(int argc, char **argv) {
    const char *dir = argc > 1 ? argv[1] : "/tmp";
    char path[512];
    snprintf(path, sizeof path, "%s/mmap-unlink-buf", dir);
    int fd = open(path, O_RDWR | O_CREAT | O_TRUNC, 0600);
    if (fd < 0) { perror("open buf"); return 2; }
    STEP("opened buffer");
    if (ftruncate(fd, SIZE) < 0) { perror("ftruncate"); return 2; }
    STEP("truncated");
    unsigned char *map = mmap(NULL, SIZE, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    if (map == MAP_FAILED) { perror("mmap"); return 2; }
    STEP("mapped");
    unlink(path);
    memset(map, 'X', SIZE);

    STEP("unlinked and filled");
    const char *text = "victim text\n";
    for (int i = 0; i < VICTIMS; i++) {
        snprintf(path, sizeof path, "%s/mmap-unlink-victim%d", dir, i);
        int v = open(path, O_RDWR | O_CREAT | O_TRUNC, 0644);
        if (v < 0) { perror("open victim"); return 2; }
        if (write(v, text, strlen(text)) < 0) { perror("write"); return 2; }
        close(v);
    }
    STEP("victims written");
    memset(map, 'Y', SIZE);
    STEP("refilled");
    msync(map, SIZE, MS_SYNC);
    STEP("synced");
    munmap(map, SIZE);
    STEP("unmapped");
    close(fd);

    STEP("closed");
    int bad = 0;
    for (int i = 0; i < VICTIMS; i++) {
        snprintf(path, sizeof path, "%s/mmap-unlink-victim%d", dir, i);
        struct stat st;
        char buf[64] = {0};
        int v = open(path, O_RDONLY);
        fstat(v, &st);
        ssize_t n = read(v, buf, sizeof buf - 1);
        close(v);
        unlink(path);
        int ok = st.st_size == (off_t)strlen(text) && n == (ssize_t)strlen(text) && memcmp(buf, text, n) == 0;
        if (!ok) {
            bad++;
            printf("victim%d CORRUPT: size %lld, starts %02x %02x %02x %02x\n", i, (long long)st.st_size,
                   (unsigned char)buf[0], (unsigned char)buf[1], (unsigned char)buf[2], (unsigned char)buf[3]);
        }
    }
    /* Phase 2: victims created after the mapped node was freed. */
    for (int i = 0; i < VICTIMS; i++) {
        snprintf(path, sizeof path, "%s/mmap-unlink-late%d", dir, i);
        int v = open(path, O_RDWR | O_CREAT | O_TRUNC, 0644);
        if (v < 0) { perror("open late victim"); return 2; }
        if (write(v, text, strlen(text)) < 0) { perror("write"); return 2; }
        char *m = mmap(NULL, strlen(text), PROT_READ, MAP_SHARED, v, 0);
        if (m == MAP_FAILED) { perror("mmap late victim"); return 2; }
        int ok = memcmp(m, text, strlen(text)) == 0;
        if (!ok) printf("late%d mapping shows %02x %02x %02x %02x\n", i,
                        (unsigned char)m[0], (unsigned char)m[1], (unsigned char)m[2], (unsigned char)m[3]);
        munmap(m, strlen(text));
        close(v);
        struct stat st;
        char buf[64] = {0};
        v = open(path, O_RDONLY);
        fstat(v, &st);
        ssize_t n = read(v, buf, sizeof buf - 1);
        close(v);
        unlink(path);
        ok = ok && st.st_size == (off_t)strlen(text) && n == (ssize_t)strlen(text) && memcmp(buf, text, n) == 0;
        if (!ok) {
            bad++;
            printf("late%d CORRUPT: size %lld, starts %02x %02x %02x %02x\n", i, (long long)st.st_size,
                   (unsigned char)buf[0], (unsigned char)buf[1], (unsigned char)buf[2], (unsigned char)buf[3]);
        }
    }
    STEP("late victims checked");
    printf("%s: %s\n", dir, bad ? "FAIL" : "PASS");
    return bad ? 1 : 0;
}
