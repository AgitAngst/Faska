"""Check image and report data in a separate process on a disposable Windows runner."""

import ctypes as c
import os
import struct
import sys
import zlib


def run():
    if os.environ.get("FASKA_TEST_RUNNER") != "github-hosted" or os.environ.get("GITHUB_ACTIONS") != "true":
        raise SystemExit("This check requires a disposable GitHub-hosted Windows runner.")

    user = c.WinDLL("user32", use_last_error=True)
    kernel = c.WinDLL("kernel32", use_last_error=True)
    user.GetClipboardData.restype = c.c_void_p
    kernel.GlobalLock.restype = c.c_void_p
    kernel.GlobalSize.restype = c.c_size_t

    def get(format_id):
        block = c.c_void_p(user.GetClipboardData(format_id))
        if not block.value:
            raise c.WinError(c.get_last_error())
        ptr = kernel.GlobalLock(block)
        if not ptr:
            raise c.WinError(c.get_last_error())
        try:
            size = kernel.GlobalSize(block)
            assert 0 < size < 1024
            return c.string_at(ptr, size)
        finally:
            kernel.GlobalUnlock(block)

    if not user.OpenClipboard(None):
        raise c.WinError(c.get_last_error())
    try:
        if sys.argv[1:] == ["report"]:
            report = get(13)  # CF_UNICODETEXT
            expected = (
                "warning\tbudget.triangles\tscene\t1001\ttriangles\tПревышен лимит.\r\n"
                "passed\tclip.range\tclip[1]\t1.25\ts\tПоза β\0"
            )
            assert report.startswith(expected.encode("utf-16-le"))
            print("Cross-process paste preserved Unicode report rows, values and units.")
            return
        assert sys.argv[1:] in ([], ["image"])
        png = get(user.RegisterClipboardFormatW("PNG"))
        dib = get(17)  # CF_DIBV5
    finally:
        user.CloseClipboard()

    assert png[:8] == b"\x89PNG\r\n\x1a\n" and struct.unpack_from(">IIBB", png, 16) == (1, 2, 8, 6)
    assert png[37:41] == b"IDAT"
    assert zlib.decompress(png[41:]) == bytes([0, 4, 5, 6, 255, 0, 1, 2, 3, 0])
    assert struct.unpack_from("<IiiHHI", dib) == (124, 1, 2, 1, 32, 3)
    assert struct.unpack_from("<I", dib, 52)[0] == 0xFF000000
    assert dib[124:132] == bytes([3, 2, 1, 0, 6, 5, 4, 255])
    print("Cross-process paste preserved both alpha values, colors and row order.")


if __name__ == "__main__":
    run()
