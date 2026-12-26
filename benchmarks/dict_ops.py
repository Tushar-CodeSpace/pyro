def main() -> None:
    d: dict[int, int] = {}
    for i in range(0, 50000):
        d[i] = i * 2
    total = 0
    for i in range(0, 50000):
        v = d.get(i)
        if v is not None:
            total += v
    print(total)


if __name__ == "__main__":
    main()
