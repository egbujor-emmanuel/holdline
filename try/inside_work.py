"""Runs in the machine: work without a pause on some memory, and a word to the outside every 50 ms of how much is done."""

import socket
import sys
import time

far, size = (sys.argv[1], 9001), int(sys.argv[2]) << 20
s = socket.create_connection(far)
s.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
memory, done, said = bytearray(size), 0, time.monotonic()
s.sendall(f"{sys.argv[3]}\n".encode())
while True:
    for _ in range(64):  # each time one byte of the next page
        done += 1
        memory[(done << 12) % size] = done & 255
    if time.monotonic() - said > 0.05:
        said = time.monotonic()
        s.sendall(f"{done}\n".encode())
