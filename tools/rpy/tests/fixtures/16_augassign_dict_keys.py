# Augmented assignment ordering, single evaluation, aliasing, and dict/attr targets
events = []
xs = [10, 20, 30]

def get_list():
    events.append("list")
    return xs

def get_index():
    events.append("idx")
    return 1

def get_rhs():
    events.append("rhs")
    return 5

get_list()[get_index()] += get_rhs()
print("xs:", xs, "events:", events)

# In-place list += aliasing and self-aliasing
a = [1, 2]
b = a
a += [3]
a += (4, 5)
print("alias:", a, b, a is b)

s = [1, 2]
s += s
print("self_iadd:", s)

# Dict augmented assignment with bool/int key aliasing
d = {True: 10, False: 20}
d[1] += 5
d[0] *= 2
print("dict_alias:", d, d[True], d[1], d[False], d[0])
print("dict_eq:", {True: "a"} == {1: "a"}, {0: "x"} == {False: "x"}, {0.0: "z"} == {0: "z"})

# Dict preserves first-inserted key on overwrite
dk = {True: "first"}
dk[1] = "second"
print("preserved:", dk)

# Unhashable dict keys raise TypeError
try:
    bad = {[1, 2]: 3}
except TypeError:
    print("unhashable list ok")

try:
    d2 = {}
    d2[(1, [2])] = 3
except TypeError:
    print("unhashable nested tuple ok")

# Object attribute augmented assignment evaluates receiver once
class Box:
    def __init__(self, v):
        self.v = v

box = Box(7)
attr_events = []

def get_box():
    attr_events.append("box")
    return box

def get_delta():
    attr_events.append("delta")
    return 3

get_box().v += get_delta()
print("box:", box.v, "attr_events:", attr_events)
