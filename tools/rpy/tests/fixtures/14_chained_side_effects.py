# Chained comparisons with side-effecting calls (must evaluate middle once and short-circuit)
log = []

def track(label, val):
    log.append(label)
    return val

print(track("a", 1) < track("b", 2) < track("c", 3) < track("d", 4))
print("log1:", log)

log = []
print(track("a", 5) < track("b", 2) < track("c", 10))
print("log2:", log)

log = []
print(track("a", 1) < track("b", 5) < track("c", 3) < track("d", 99))
print("log3:", log)

# Mixed operators including in / not in / is not
xs = [1, 2, 3]
print(1 in xs is not None)
print(0 < 2 <= 2 < 5 != 6)
