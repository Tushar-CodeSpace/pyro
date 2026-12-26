class PoolWorker:
    def __init__(self, bias: int) -> None:
        self.bias = bias

    def run(self, kind: int, x: int) -> int:
        if kind == 0:
            return (x * 3 + self.bias) % 997
        elif kind == 1:
            return (x * 2 + self.bias) % 997
        else:
            return ((1000 - x) + self.bias) % 997


def main() -> None:
    w = PoolWorker(7)
    total = 0
    for i in range(0, 100000):
        total += w.run(i % 3, i % 500)
    print(total)


if __name__ == "__main__":
    main()
