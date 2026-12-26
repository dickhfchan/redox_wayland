#!/usr/bin/env python3
"""find-cubeb-init.py LIBXUL: prints a C header that says where cubeb_init is in it"""
import struct
import sys

CODE = 32  # bytes of cubeb_init to know it by


def main(path):
    with open(path, "rb") as f:
        def at(offset, size):
            f.seek(offset)
            return f.read(size)

        head = at(0, 64)
        if head[:6] != b"\x7fELF\x02\x01":
            sys.exit(f"{path}: not a 64 bit little endian ELF file")
        table, = struct.unpack_from("<Q", head, 40)
        size, count = struct.unpack_from("<HH", head, 58)
        sections = [struct.unpack("<IIQQQQIIQQ", at(table + i * size, 64)) for i in range(count)]
        found = {}
        for s in sections:
            if s[1] != 2:  # SHT_SYMTAB
                continue
            names = at(sections[s[6]][4], sections[s[6]][5])
            for name, _, _, section, value, _ in struct.iter_unpack("<IBBHQQ", at(s[4], s[5])):
                text = names[name:names.index(b"\0", name)]
                if text in (b"cubeb_init", b"XRE_GetBootstrap"):
                    found.setdefault(text, []).append((value, sections[section]))
        for name in b"cubeb_init", b"XRE_GetBootstrap":
            if len(found.get(name, [])) != 1:
                sys.exit(f"{path}: {name.decode()} found {len(found.get(name, []))} times, not once")
        value, section = found[b"cubeb_init"][0]
        code = at(value - section[3] + section[4], CODE)
    print(f"#define CUBEB_INIT_OFFSET ({value - found[b'XRE_GetBootstrap'][0][0]}L)")
    print("#define CUBEB_INIT_CODE {" + ", ".join(f"0x{b:02x}" for b in code) + "}")


main(sys.argv[1])
