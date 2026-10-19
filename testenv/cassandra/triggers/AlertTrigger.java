package hu.wds.waterdata;

import java.math.BigDecimal;
import java.util.Collection;
import java.util.Collections;
import java.util.Date;

import org.apache.cassandra.cql3.ColumnIdentifier;
import org.apache.cassandra.cql3.QueryProcessor;
import org.apache.cassandra.cql3.UntypedResultSet;
import org.apache.cassandra.db.Mutation;
import org.apache.cassandra.db.marshal.DecimalType;
import org.apache.cassandra.db.marshal.Int32Type;
import org.apache.cassandra.db.marshal.TimestampType;
import org.apache.cassandra.db.partitions.Partition;
import org.apache.cassandra.db.partitions.PartitionUpdate;
import org.apache.cassandra.db.rows.Cell;
import org.apache.cassandra.db.rows.Row;
import org.apache.cassandra.db.rows.Unfiltered;
import org.apache.cassandra.db.rows.UnfilteredRowIterator;
import org.apache.cassandra.schema.ColumnMetadata;
import org.apache.cassandra.schema.Schema;
import org.apache.cassandra.schema.TableMetadata;
import org.apache.cassandra.triggers.ITrigger;
import org.apache.cassandra.utils.TimeUUID;

// Raises a row in `alerts` for every reading at or above the station's warning level.
public class AlertTrigger implements ITrigger
{
    private static final BigDecimal RED_MARGIN = BigDecimal.valueOf(50);

    public Collection<Mutation> augment(Partition update)
    {
        String keyspace = update.metadata().keyspace;
        TableMetadata alerts = Schema.instance.getTableMetadata(keyspace, "alerts");
        ColumnMetadata levelColumn = update.metadata().getColumn(ColumnIdentifier.getInterned("level_cm", true));
        if (alerts == null || levelColumn == null)
            return null;

        int stationId = Int32Type.instance.compose(update.partitionKey().getKey());
        UntypedResultSet station = QueryProcessor.executeInternal(
            "SELECT warning_level_cm, alarm_level_cm FROM " + keyspace + ".stations WHERE station_id = ?", stationId);
        if (station.isEmpty())
            return null;
        BigDecimal warning = DecimalType.instance.compose(station.one().getBytes("warning_level_cm"));
        BigDecimal alarm = DecimalType.instance.compose(station.one().getBytes("alarm_level_cm"));

        PartitionUpdate.SimpleBuilder builder = null;
        try (UnfilteredRowIterator rows = update.unfilteredIterator())
        {
            while (rows.hasNext())
            {
                Unfiltered unfiltered = rows.next();
                if (!unfiltered.isRow())
                    continue;
                Row row = (Row) unfiltered;
                Cell<?> cell = row.getCell(levelColumn);
                if (cell == null || cell.isTombstone())
                    continue;
                BigDecimal level = DecimalType.instance.compose(cell.buffer());
                String status = level.compareTo(alarm.add(RED_MARGIN)) >= 0 ? "red"
                              : level.compareTo(alarm) >= 0 ? "orange"
                              : level.compareTo(warning) >= 0 ? "yellow"
                              : null;
                if (status == null)
                    continue;
                Date measuredAt = TimestampType.instance.compose(row.clustering().bufferAt(0));
                if (builder == null)
                    builder = PartitionUpdate.simpleBuilder(alerts, stationId);
                builder.row(measuredAt)
                       .add("alert_id", TimeUUID.Generator.nextTimeUUID())
                       .add("level", status)
                       .add("water_level_cm", level)
                       .add("acknowledged", false);
            }
        }
        return builder == null ? null : Collections.singletonList(builder.buildAsMutation());
    }
}
