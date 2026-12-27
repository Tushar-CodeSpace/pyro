# List and dict comprehensions with Python 3 scoping rules
squares = [x * x for x in range(6)]
evens = [x for x in range(10) if x % 2 == 0]
multi_if = [x for x in range(20) if x % 2 == 0 if x % 3 == 0]
ternary = [x if x % 2 == 0 else -x for x in range(6)]
nested = [(i, j) for i in range(3) for j in range(i + 1)]
pairs = [(k, v) for k, v in enumerate(["a", "b", "c"])]
matrix = [[i * 3 + j for j in range(3)] for i in range(3)]

print("squares:", squares)
print("evens:", evens)
print("multi_if:", multi_if)
print("ternary:", ternary)
print("nested:", nested)
print("pairs:", pairs)
print("matrix:", matrix)

# Dict comprehensions with filters and key aliasing
sq_dict = {x: x * x for x in range(5)}
filt_dict = {k: v * 10 for k, v in [("a", 1), ("b", 2), ("c", 3)] if v >= 2}
alias_dict = {k: k for k in [True, 1, False, 0]}
print("sq_dict:", sq_dict)
print("filt_dict:", filt_dict)
print("alias_dict:", alias_dict)

# Loop variable scoping: comprehension variable must NOT leak into enclosing scope
x = 42
ys = [x for x in range(4)]
print("no_leak_mod:", x, ys)

def check_fn_scope(factor):
    i = 99
    res = [i * factor for i in range(4)]
    return i, res

print("no_leak_fn:", check_fn_scope(10))

# Outermost iterable evaluated in enclosing scope
def use_outer_iter():
    items = [1, 2, 3]
    return [items + 10 for items in items]

print("outer_iter:", use_outer_iter())

# Unhashable key inside dict comprehension raises TypeError
try:
    bad = {[i]: i for i in range(2)}
except TypeError:
    print("dictcomp unhashable ok")

# Late-binding closure inside list comprehension
fns = [lambda: i for i in range(3)]
print("comp_closure:", fns[0](), fns[1](), fns[2]())
