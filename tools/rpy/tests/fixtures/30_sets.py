# Sets, set comprehensions, set methods, bitwise set ops, and numeric aliasing
s = {1, 2, 2, 3, 4}
print("len:", len(s), "has2:", 2 in s, "has9:", 9 not in s, "sorted:", sorted(s))

s.add(5)
s.add(3)
s.discard(2)
s.discard(999)
s.remove(4)
print("after mut:", sorted(s))

try:
    s.remove(999)
except KeyError:
    print("remove missing ok")

# Empty set vs empty dict
empty_s = set()
print("empty:", empty_s, len(empty_s), bool(empty_s), type(empty_s))
print("from_iter:", sorted(set([3, 1, 2, 1, 3])))

# Operators and methods
a = {1, 2, 3}
b = {2, 3, 4}
print("union:", sorted(a | b), sorted(a.union(b)))
print("inter:", sorted(a & b), sorted(a.intersection(b)))
print("diff:", sorted(a - b))
print("symdiff:", sorted(a ^ b))
print("eq:", {3, 1, 2} == {2, 3, 1}, {1, 2} != {1, 3})

# Bitwise integer operators still work
print("bits:", 6 | 3, 6 & 3, 6 ^ 3)

# Numeric aliasing in sets
alias = {True, 1, 1.0, False, 0, 0.0, -0.0}
print("alias_len:", len(alias), 1 in alias, False in alias)

# Set comprehension with filter and non-leaking loop variable
x = 77
evens = {x * 2 for x in range(8) if x % 2 == 0}
print("setcomp:", x, sorted(evens))

# Unhashable set element raises TypeError
try:
    bad = {[1, 2]}
except TypeError:
    print("unhashable set elem ok")

try:
    bad2 = {{1}}
except TypeError:
    print("unhashable nested set ok")

# Membership / iteration over set
total = 0
for v in {10, 20, 30}:
    total += v
print("sum:", total)
