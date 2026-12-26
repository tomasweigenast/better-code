Remove the code that computed the totals of the cart in the browser, now that `api` returns them.

**Goal.** Nothing in `web` adds, rounds or converts money any more. The pages show what `GET /cart/{id}/totals` returns, and a page that still needs a number of its own asks for it there.

**What is already there.** The endpoint is in `api/src/cart/totals.rs`, with its types in `api/src/cart/types.rs`. The page of the cart uses it through `web/src/cart/useTotals.ts`. The old code is in `web/src/money/`: `round.ts`, `sum.ts`, `tax.ts` and `convert.ts`, with their tests beside them.

## What to remove

- `web/src/money/round.ts` and `web/src/money/sum.ts`, with `roundHalfUp`, `roundLine` and `sumLines`
- `web/src/money/tax.ts`: only the invoices page imported `taxOf`, and it reads `line.tax` now
- The `LEGACY_TOTALS` flag, in `web/src/flags.ts`, `web/.env.example` and `infra/variables.tf`
- The tests of what you remove, and only those: the ones in `web/src/cart/` cover the page and stay

Keep `web/src/money/format.ts`. It turns cents into text with `Intl.NumberFormat`, and every page uses it: `formatMoney(1999, "EUR")` is `€19.99`.

## How to look for the ones that use it

Run these from `web/`. The first one lists the imports, and the second one the arithmetic that somebody copied instead of importing it:

```sh
rg --files-with-matches "from ['\"](@/|\.\./)+money/(round|sum|tax|convert)['\"]" src
rg --line-number "Math\.(round|floor|ceil)\(.*(price|total|tax|amount)" src --glob '!*.test.ts'
rg --line-number "toFixed\(2\)" src --glob '!src/money/format.ts'
pnpm exec tsc --noEmit
pnpm exec eslint src --max-warnings 0
pnpm exec vitest run src/cart src/checkout src/invoices
```

A file that appears in the second list is not always wrong. The width of a bar in `src/reports/Bars.tsx` uses `Math.round` on a total to choose pixels, and that is fine: it is not money that somebody pays.

## The pages, one by one

1. **Cart** (`src/cart/CartPage.tsx`). It already uses `useTotals`. Remove the fallback under `if (flags.LEGACY_TOTALS)`, and the `previousTotals` state that only the fallback used.
2. **Checkout** (`src/checkout/Summary.tsx`). It calls `sumLines(cart.lines)` for the line above the button. Use `totals.payable`, and show the `Skeleton` that the cart shows while `totals.isPending`.
3. **Invoices** (`src/invoices/InvoiceTable.tsx`). It rounds each line and then adds them, so it can differ from the order by a cent. Show `invoice.total` as it comes.
4. **Emails** (`src/emails/OrderPlaced.tsx`). It is rendered in the server, without hooks. It receives `totals` in its props: `renderOrderPlaced({ order, totals })`.

## The shape of the answer

Both sides have these types since the first stage. Do not change them here:

```ts
export interface CartTotals {
  /** What the lines cost before discounts and taxes, in cents. */
  subtotal: number;
  /** Always positive: it is taken away from the subtotal. */
  discount: number;
  /** One for each rate, in the order in which they are shown. */
  taxes: { rate: string; base: number; amount: number }[];
  shipping: number | null;
  /** What the customer pays, in cents. The only one that a payment may use. */
  payable: number;
  currency: "EUR" | "USD" | "GBP";
  /** Changes with each change of the cart, so an old answer can be told apart. */
  revision: number;
}

export function useTotals(cart: CartId): UseQueryResult<CartTotals> {
  return useQuery({
    queryKey: ["cart", cart, "totals"],
    queryFn: ({ signal }) => http.get<CartTotals>(`/cart/${cart}/totals`, { signal }),
    staleTime: 0,
  });
}
```

**Careful with `shipping`.** It is `null` until there is an address, and that is not the same as `0`, which is free. The old `sumLines` treated both as `0`: a page that did `shipping ?? 0` has to say *Calculated at the next step* instead.

**Careful with `revision`.** `useTotals` can answer with the totals of the cart before the last change. `CartPage` compares `totals.revision` with `cart.revision` and keeps the `Skeleton` until they match. `Summary` has to do the same, or the button can show a price that is not the one that `POST /orders` charges.

## Files

You may change `web/src/**`, `web/.env.example` and `infra/variables.tf`. Do not change `api/**`, `web/src/money/format.ts` or the lock files. The page of the reports belongs to other work that is going on now: leave `web/src/reports/**` as it is, also if one of the searches above finds something in it.

## When it is done

- The two first searches find nothing outside of `src/reports/`
- `tsc`, `eslint` and the tests of `cart`, `checkout` and `invoices` pass
- `web/src/money/` has only `format.ts`, `format.test.ts` and `index.ts`
- In the summary, say **which pages changed the number that they show**, with an example of before and after, and what you **did not** remove and why
