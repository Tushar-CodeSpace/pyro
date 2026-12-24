def fib(n: int) -> int:
    if n <= 1:
        return n
    a = 0
    b = 1
    for _ in range(2, n + 1):
        tmp = a + b
        a = b
        b = tmp
    return b


def main() -> None:
    total = 0
    for i in range(0, 200000):
        total += fib(30) % 97
        if i == 0:
            pass
    print(total)


if __name__ == "__main__":
    main()
