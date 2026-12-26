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

## What was decided before, and why

- **The totals come from one place.** `GET /cart/{id}/totals` is the only source of `subtotal`, `discount`, `shipping`, `tax` and `payable`, and all of them are integers in cents of `totals.currency`. A page that needs a number that is not there, such as the saving of one line in `src/cart/LineSaving.tsx`, asks for a new field in `CartTotals` (`api/src/cart/types.rs`) instead of computing it from `line.price` and `line.quantity`: the discount of `api/src/cart/discount.rs` is shared between the lines with `split_evenly`, whose last line takes the cents that are left, and nobody can repeat that in `web` without copying it. If the field does not exist yet, leave the page as it is, write it in the summary and do not add it here, because `api` belongs to the stage **endpoint** and two stages that change `types.rs` at the same time end in a conflict.

- **An old total is never shown as a new one.** While `totals.isPending` is true the page shows `TotalsSkeleton`, and while `totals.isPlaceholderData` is true it shows the last value with `aria-busy="true"` and the class `is-stale`, as `src/cart/CartPage.tsx` does today. `useTotals` already keeps the last answer with `placeholderData: keepPreviousData`, so `previousTotals`, `useRef` and the `useEffect` that copied one into the other are not needed: remove them from `src/checkout/Summary.tsx`, `src/checkout/SummaryLine.tsx` and `src/cart/MiniCart.tsx`. The test `keeps the last total while the next one loads`, in `src/cart/MiniCart.test.tsx`, has to pass without changes, since it looks at the text on the page and not at the state.

- **The errors are the ones of `api`.** The endpoint answers `404` with `cart_not_found`, `409` with `cart_changed` and `422` with `currency_not_supported`, and `src/http/errors.ts` turns each `code` into a message with `messageOf(error)`. The old code caught everything in `sumLines`, returned `0` and went on, which is how an order of `€0.00` reached the invoices once. Don't put a `try` around `useTotals`, don't use `?? 0` nor `|| 0` on a total, and don't hide the error with `throwOnError: false`: a page without its totals shows `<TotalsError onRetry={totals.refetch} />`, and the button of `src/checkout/PayButton.tsx` stays `disabled` until `totals.data` is there and `totals.isFetching` is false.

- **The rounding of the invoices is not touched.** `src/invoices/InvoiceTable.tsx` reads `invoice.total`, `invoice.tax` and `line.total` as `api` stored them on the day of the order, even when `convertAt(invoice.rate)` would give another cent today. The function `roundHalfUp` rounds `2.5` to `3` and `api` rounds it to `2`, with ties to even, so the invoices from before `2024-03-01` differ from what `GET /cart/{id}/totals` would say for the same lines. That is right, it is explained in `docs/adr/0014-rounding.md`, and `src/invoices/legacy.test.ts` has the three invoices that showed it: `INV-20931`, `INV-20944` and `INV-21007`. If one of those tests fails, the change is wrong and not the test.

- **What the reports use stays, for now.** `src/reports/Bars.tsx`, `src/reports/useSeries.ts` and `src/reports/export.ts` import `sum` from `src/lib/array.ts`, not from `src/money/sum.ts`, although the names look alike. `rg "money/sum"` does not find them, and `rg "sum\("` finds `34` places that have nothing to do with money. Before removing anything that is called `sum`, look at its import with `pnpm exec tsc --noEmit --traceResolution`, or ask the editor for `Go to definition`: the last time somebody removed the wrong one, `export.ts` wrote `NaN` in the column `total` of every `.csv` for two days, and the checks did not see it because `src/reports/export.test.ts` only compared the names of the columns.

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
