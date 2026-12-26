"""UDP relay that loses, delays and duplicates packets, to test the receiver on one PC.

usage: python bad_network.py LISTEN_PORT DEST_PORT LOSS_% JITTER_MS DUP_% SECONDS
"""
import heapq
import random
import socket
import sys
import time

listen, dest = int(sys.argv[1]), int(sys.argv[2])
loss, jitter, dup, secs = (float(a) for a in sys.argv[3:7])
random.seed(1)
rx = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
rx.bind(("127.0.0.1", listen))
tx = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
queue, count, lost, doubled = [], 0, 0, 0
end = time.perf_counter() + secs
while (now := time.perf_counter()) < end:
    while queue and queue[0][0] <= now:
        tx.sendto(heapq.heappop(queue)[2], ("127.0.0.1", dest))
    rx.settimeout(max(0.0005, min(0.002, queue[0][0] - now)) if queue else 0.002)
    try:
        data = rx.recv(2048)
    except TimeoutError:
        continue
    count += 1
    if random.random() * 100 < loss:
        lost += 1
        continue
    for _ in range(2 if random.random() * 100 < dup else 1):
        heapq.heappush(queue, (time.perf_counter() + random.random() * jitter / 1000, count + random.random(), data))
        doubled += 1
print(f"relay: {count} in, {lost} dropped, {doubled - (count - lost)} duplicated")
