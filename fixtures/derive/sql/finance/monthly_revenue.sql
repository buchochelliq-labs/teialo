create or replace table finance.monthly_revenue as
select
    date_trunc('month', o.ordered_at) as month,
    -- The financial year starts in April.
    year(add_months(o.ordered_at, -3)) as financial_year,
    case when c.country in ('GB', 'IE') then 'UK & Ireland' else c.country end as market,
    sum(o.net_revenue) as net_revenue
from sales.fct_orders as o
join sales.dim_customers as c on c.customer_id = o.customer_id
where o.ordered_at >= date '2021-04-01'
group by all;
