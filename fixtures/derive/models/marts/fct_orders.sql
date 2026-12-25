{{ config(materialized='table') }}

with latest as (

    select *
    from {{ ref('stg_orders') }}
    qualify row_number() over (partition by order_id order by updated_at desc) = 1

)

select
    order_id,
    customer_id,
    ordered_at,
    status,
    gross_amount - discount_amount - refunded_amount as net_revenue
from latest
where status <> 'cancelled'
    and not is_test_order
