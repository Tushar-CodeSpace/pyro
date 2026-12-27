# Variadic functions (*args, **kwargs) and call-site unpacking (*expr, **expr)
def collect(a, b=10, *args, **kwargs):
    print("collect:", a, b, args, kwargs)

collect(1)
collect(1, 2, 3, 4)
collect(1, 2, 3, x=9, y=8)
collect(1, y=7, x=6)

def sum_all(*nums):
    total = 0
    for n in nums:
        total += n
    return total

print("sum_all:", sum_all(), sum_all(1, 2, 3, 4))

# Call-site unpacking
xs = [10, 20, 30]
print("unpack_pos:", sum_all(*xs), sum_all(5, *xs, 40))

extra = {"x": 100, "y": 200}
collect(*[1, 2, 3], **extra)
collect(9, z=3, **extra)

# Variadic lambda
add_var = lambda first, *rest: first + sum(rest)
print("var_lambda:", add_var(10, 1, 2, 3))

# Invalid **kwargs unpack raises TypeError
try:
    collect(1, **123)
except TypeError:
    print("non-dict kw unpack ok")

try:
    collect(1, **{1: "bad"})
except TypeError:
    print("non-str kw key ok")
