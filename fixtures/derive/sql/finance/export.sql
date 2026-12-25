-- Nightly export for the auditors.
-- password = 'harbour-Kite-4471'
copy into '/Volumes/finance/export/monthly_revenue'
from (select * from finance.monthly_revenue where month < date_trunc('month', current_date))
fileformat = csv;
