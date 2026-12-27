# Functions, recursion, default arguments, closures, lambdas
def fib(n):
    if n <= 1:
        return n
    return fib(n - 1) + fib(n - 2)

print(fib(0), fib(1), fib(10))

def greet(name, greeting="Hello", punct="!"):
    return f"{greeting}, {name}{punct}"

print(greet("Ada"))
print(greet("Ada", "Hi"))
print(greet("Ada", punct="."))

# Closure capturing enclosing variable (read + late binding)
def make_adder(n):
    def add(x):
        return x + n
    return add

add5 = make_adder(5)
print(add5(10), make_adder(100)(23))

# Stateful counter factory using mutable container cell
def make_counter(start=0):
    box = [start]
    def inc(step=1):
        box[0] += step
        return box[0]
    return inc

c1 = make_counter()
c2 = make_counter(10)
print(c1(), c1(), c1(5), c2(), c2(2))

# Multi-level nested closure
def outer(a):
    def middle(b):
        def inner(c):
            return a * 100 + b * 10 + c
        return inner
    return middle

print(outer(3)(4)(5))

# Lambdas and higher-order functions
def apply_twice(f, x):
    return f(f(x))

print(apply_twice(lambda v: v * 2 + 1, 3))
make_mul = lambda k: (lambda x: x * k)
print(make_mul(6)(7))

# Implicit None return
def noop():
    pass

print(noop())

# Nested mutual recursion
def nested_even(n):
    def ev(k):
        return True if k == 0 else od(k - 1)
    def od(k):
        return False if k == 0 else ev(k - 1)
    return ev(n)

print(nested_even(8), nested_even(7))
