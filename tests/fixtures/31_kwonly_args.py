# Keyword-only parameters (bare * and after *args), defaults, and validation errors
def bare_star(a, *, key=10, flag=False):
    return (a, key, flag)

print(bare_star(1))
print(bare_star(1, key=20))
print(bare_star(1, flag=True, key=5))

def mixed_kwonly(a, *args, req, opt=99, **kwargs):
    print("mixed:", a, args, req, opt, kwargs)

mixed_kwonly(1, 2, 3, req="ok")
mixed_kwonly(1, req="hi", opt=42, extra=7)

# Required keyword-only parameter before defaulted keyword-only parameter
def order_kwonly(*, first=1, second, third=3):
    return (first, second, third)

print(order_kwonly(second=2))
print(order_kwonly(first=10, second=20, third=30))

# Keyword-only lambda
kw_lam = lambda x, *, mult=2: x * mult
print("kw_lam:", kw_lam(5), kw_lam(5, mult=4))

# Missing required keyword-only argument raises TypeError
try:
    order_kwonly()
except TypeError:
    print("missing kwonly ok")

# Too many positional arguments when only bare * is used
try:
    bare_star(1, 2)
except TypeError:
    print("extra pos bare star ok")

# Duplicate keyword via **kwargs unpacking raises TypeError
try:
    bare_star(1, key=5, **{"key": 6})
except TypeError:
    print("dup kwarg unpack ok")

# Positional and keyword conflict raises TypeError
try:
    bare_star(1, a=2)
except TypeError:
    print("pos+kw conflict ok")
