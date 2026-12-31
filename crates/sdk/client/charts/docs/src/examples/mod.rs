//! What the pages show running, and what they show as source. Those with a
//! chart are lazy: on web, each is fetched when its page opens.

use docs_kit::lazy_example;

pub mod area_fill;
pub mod bar_tooltip;
pub mod beside_a_number;
pub mod busy_hours;
pub mod chart_as_svg;
pub mod disk_gauge;
pub mod first_chart;
pub mod follow_one;
pub mod goals;
pub mod join_the_points;
pub mod keep_on_screen;
pub mod limits;
pub mod live_readings;
pub mod load_late;
pub mod look;
pub mod new_numbers;
pub mod over_budget;
pub mod readout;
pub mod reads_and_writes;
pub mod six_hourly;
pub mod tick_labels;
pub mod two_groups;
pub mod where_from;
pub mod zoom_and_pan;

lazy_example!(area_fill::AreaUnderLine);
lazy_example!(bar_tooltip::BarTooltip);
lazy_example!(beside_a_number::BesideANumber);
lazy_example!(busy_hours::BusyHours);
lazy_example!(disk_gauge::DiskGauge);
lazy_example!(first_chart::FirstChart);
lazy_example!(follow_one::FollowOne);
lazy_example!(goals::Goals);
lazy_example!(join_the_points::JoinThePoints);
lazy_example!(limits::Limits);
lazy_example!(live_readings::LiveReadings);
lazy_example!(new_numbers::NewNumbers);
lazy_example!(over_budget::OverBudget);
lazy_example!(readout::Readout);
lazy_example!(reads_and_writes::ReadsAndWrites);
lazy_example!(six_hourly::SixHourly);
lazy_example!(tick_labels::TickLabels);
lazy_example!(two_groups::TwoGroups);
lazy_example!(where_from::WhereFrom);
lazy_example!(zoom_and_pan::ZoomAndPan);
