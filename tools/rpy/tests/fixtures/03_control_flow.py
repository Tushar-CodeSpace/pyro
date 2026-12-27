# Control flow: if/elif/else, while, for, break, continue, pass, loop else
for n in range(-1, 3):
    if n < 0:
        print("neg")
    elif n == 0:
        print("zero")
    else:
        print("pos", n)

total = 0
i = 0
while i < 10:
    i += 1
    if i % 2 == 0:
        continue
    if i > 7:
        break
    total += i
print(total)

# While-else and for-else
for k in range(3):
    pass
else:
    print("for exhausted")

for k in range(5):
    if k == 2:
        break
else:
    print("should not print")

w = 0
while w < 2:
    w += 1
else:
    print("while exhausted", w)

# Iterate over list, tuple, str, dict, range
for item in [1, 2]:
    print(item, end=" ")
for item in (3, 4):
    print(item, end=" ")
for ch in "ab":
    print(ch, end=" ")
for k in {"x": 1, "y": 2}:
    print(k, end=" ")
for r in range(5, 0, -2):
    print(r, end=" ")
print()

# Unpacking in for loop
for idx, val in enumerate(["p", "q"]):
    print(idx, val)
