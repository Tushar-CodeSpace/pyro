# Set mutators (pop, clear, update) and immutable hashable frozenset
s = {1, 2}
s.update([2, 3, 4], (4, 5))
print("after update:", sorted(s))

popped = s.pop()
print("popped_in_range:", 1 <= popped <= 5, "len:", len(s))

s.clear()
print("after clear:", s, len(s), bool(s))

try:
    s.pop()
except KeyError:
    print("pop empty ok")

# frozenset basics
empty_fs = frozenset()
fs1 = frozenset([1, 2, 3, 2])
fs2 = frozenset([3, 1, 2])
print("empty_fs:", empty_fs, len(empty_fs), bool(empty_fs), type(empty_fs))
print("eq:", fs1 == fs2, fs1 == {3, 2, 1}, {1, 2, 3} == fs2)

# frozenset as dict keys and set elements
d = {fs1: "found"}
print("dict_lookup:", d[fs2], d[frozenset({2, 3, 1})])
nested = {frozenset([1, 2]), frozenset([2, 1]), frozenset([3, 4])}
print("nested_len:", len(nested), frozenset({2, 1}) in nested)

# Operators preserve left operand type
fs_a = frozenset([1, 2, 3])
fs_b = frozenset([2, 3, 4])
print("fs_union:", sorted(fs_a | fs_b), type(fs_a | fs_b))
print("fs_inter:", sorted(fs_a & fs_b), type(fs_a & fs_b))
print("fs_diff:", sorted(fs_a - fs_b), type(fs_a - fs_b))
print("fs_sym:", sorted(fs_a ^ fs_b), type(fs_a ^ fs_b))
print("mixed_types:", type(fs_a | {5}), type({5} | fs_a))
print("fs_methods:", sorted(fs_a.union([4])), sorted(fs_a.intersection([2, 9])))

# frozenset is immutable
try:
    fs_a.add(9)
except AttributeError:
    print("frozenset immutable ok")
