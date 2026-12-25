// What a file holds after it was made shorter and longer again, and how long
// it is for read, write back and copies while it is mapped.
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

static int failures;
static char buf[1 << 20];
#define CHECK(what, cond) do { int ok_ = (cond); if (!ok_) failures++; \
    printf("%s %s\n", ok_ ? "ok  " : "FAIL", what); } while (0)

static int create(const char *path, size_t size) {
    int fd = open(path, O_RDWR | O_CREAT | O_TRUNC, 0600);
    if (fd < 0) { perror(path); exit(2); }
    memset(buf, 'x', size);
    if (write(fd, buf, size) != (ssize_t)size) { perror("write"); exit(2); }
    // As if another program had written it
    close(fd);
    fd = open(path, O_RDWR);
    if (fd < 0) { perror(path); exit(2); }
    return fd;
}

static long size_of(int fd) {
    struct stat st;
    return fstat(fd, &st) ? -1 : (long)st.st_size;
}

// All bytes from `from` to `to` are `value`
static int all(int fd, size_t from, size_t to, char value) {
    memset(buf, '?', sizeof buf);
    if (pread(fd, buf, to - from, from) != (ssize_t)(to - from)) return 0;
    for (size_t i = 0; i < to - from; i++) if (buf[i] != value) return 0;
    return 1;
}

int main(int argc, char **argv) {
    const char *path = argc > 1 ? argv[1] : "file-size-test.tmp";
    static const size_t sizes[] = {100, 5000, 200000, 600000};
    char what[100];
    int fd;

    for (int i = 0; i < 4; i++) {
        size_t size = sizes[i], cut = size / 3;
        fd = create(path, size);
        ftruncate(fd, cut);
        ftruncate(fd, size);
        snprintf(what, 100, "%zu bytes: zeros after truncate down and up", size);
        CHECK(what, all(fd, 0, cut, 'x') && all(fd, cut, size, 0));
        close(fd);

        fd = create(path, size);
        ftruncate(fd, cut);
        pwrite(fd, "y", 1, size - 1);
        snprintf(what, 100, "%zu bytes: zeros in the hole before a write", size);
        CHECK(what, all(fd, 0, cut, 'x') && all(fd, cut, size - 1, 0) && all(fd, size - 1, size, 'y'));
        close(fd);

        fd = create(path, size);
        ftruncate(fd, 0);
        ftruncate(fd, size);
        snprintf(what, 100, "%zu bytes: zeros after truncate to nothing", size);
        CHECK(what, all(fd, 0, size, 0));
        close(fd);
    }

    fd = create(path, 5000);
    char *map = mmap(0, 5000, PROT_READ, MAP_PRIVATE, fd, 0);
    CHECK("map", map != MAP_FAILED && map[4999] == 'x');
    CHECK("read of a mapped file ends where it ends", pread(fd, buf, 8192, 0) == 5000);
    CHECK("read at the end of a mapped file", pread(fd, buf, 100, 5000) == 0);
    CHECK("read behind the end of a mapped file", pread(fd, buf, 100, 6000) == 0);
    ftruncate(fd, 1000);
    ftruncate(fd, 5000);
    CHECK("mapped: zeros after truncate down and up", all(fd, 1000, 5000, 0));
    munmap(map, 5000);
    close(fd);

    fd = create(path, 5000);
    map = mmap(0, 5000, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    CHECK("map for writing", map != MAP_FAILED);
    map[4999] = 'z';
    // relibc does not have msync yet
    if (msync(map, 5000, MS_SYNC) && errno == ENOSYS) printf("skip msync\n");
    else CHECK("size after msync", size_of(fd) == 5000);
    munmap(map, 5000);
    CHECK("size after munmap", size_of(fd) == 5000);
    CHECK("what was written to the map", all(fd, 4999, 5000, 'z'));
    close(fd);

    fd = create(path, 5000);
    map = mmap(0, 5000, PROT_READ, MAP_SHARED, fd, 0);
    CHECK("map to read", map != MAP_FAILED && map[10] == 'x');
    munmap(map, 5000);
    pwrite(fd, "new", 3, 10);
    map = mmap(0, 5000, PROT_READ, MAP_SHARED, fd, 0);
    CHECK("map after a write has the new data", map != MAP_FAILED && !memcmp(map + 10, "new", 3));
    munmap(map, 5000);
    close(fd);

    fd = create(path, 5000);
    map = mmap(0, 5000, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    map[10] = 'm';
    munmap(map, 5000);
    pwrite(fd, "new", 3, 10);
    CHECK("fsync", fsync(fd) == 0);
    CHECK("fsync keeps what was written after munmap", pread(fd, buf, 3, 10) == 3 && !memcmp(buf, "new", 3));
    map = mmap(0, 5000, PROT_READ, MAP_SHARED, fd, 0);
    munmap(map, 5000);
    ftruncate(fd, 100);
    ftruncate(fd, 5000);
    CHECK("was mapped: zeros after truncate down and up", all(fd, 100, 5000, 0));
    close(fd);

    // As a program is mapped: the file does not end with a page
    fd = create(path, 9000);
    map = mmap(0, 8192, PROT_READ, MAP_PRIVATE, fd, 0);
    char *end = mmap(0, 4096, PROT_READ, MAP_PRIVATE, fd, 8192);
    CHECK("map in parts", map[0] == 'x' && end[807] == 'x' && end[808] == 0);
    CHECK("read of the last page", pread(fd, buf, 4096, 8192) == 808);
    CHECK("read at the end, mapped in parts", pread(fd, buf, 100, 9000) == 0);
    munmap(map, 8192);
    munmap(end, 4096);
    close(fd);

    unlink(path);
    printf("%s\n", failures ? "file-size-test FAILED" : "file-size-test OK");
    return failures != 0;
}
