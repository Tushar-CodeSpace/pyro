# Integer and float arithmetic matching Python 3 semantics
print(1 + 2, 10 - 3, 4 * 5, 4 / 2, 7 / 2)
print(7 // 2, -7 // 2, 7 // -2, -7 // -2)
print(7 % 2, -7 % 2, 7 % -2, -7 % -2)
print(7.0 // 2.0, -7.0 // 2.0, 7.0 // -2.0, -7.0 // -2.0)
print(7.0 % 2.0, -7.0 % 2.0, 7.0 % -2.0, -7.0 % -2.0)
print(2 ** 10, 2 ** 3 ** 2, -2 ** 2, (-2) ** 2, 2 ** -1)
print(True + True, False + 5, True * 3, +(-4))
print(0x10, 0o10, 0b1010, 1_000_000)

# Augmented assignment
x = 10
x += 5
x -= 3
x *= 2
x //= 5
x %= 3
x **= 4
print(x)
